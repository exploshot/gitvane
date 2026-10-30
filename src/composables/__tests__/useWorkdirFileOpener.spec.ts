import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import { useWorkdirFileOpener } from '@/composables/useWorkdirFileOpener'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { INDEX_BUSY_ERROR_CODE } from '@/constants/indexedHistory'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError } from '@/types/generated/bindings'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'

const { openWorkdirFile, revealWorkdirFile } = vi.hoisted(() => ({
  openWorkdirFile: vi.fn(), revealWorkdirFile: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { openWorkdirFile, revealWorkdirFile } }))

const REPO_PATH = '/repo'
const FILE_PATH = 'src/main.ts'
const refusal: IpcError = { code: 'validation', message: 'Outside the working directory' }

beforeEach(() => {
  setActivePinia(createPinia())
  openWorkdirFile.mockReset()
  revealWorkdirFile.mockReset()
})

describe('useWorkdirFileOpener', () => {
  it('sends both actions to the validating IPC commands rather than a path built in the webview', async () => {
    openWorkdirFile.mockResolvedValue({ status: 'ok', data: null })
    revealWorkdirFile.mockResolvedValue({ status: 'ok', data: null })
    const opener = useWorkdirFileOpener()
    await opener.open(REPO_PATH, FILE_PATH)
    await opener.reveal(REPO_PATH, FILE_PATH)
    expect(openWorkdirFile).toHaveBeenCalledTimes(1)
    expect(openWorkdirFile).toHaveBeenCalledWith(REPO_PATH, FILE_PATH)
    expect(revealWorkdirFile).toHaveBeenCalledTimes(1)
    expect(revealWorkdirFile).toHaveBeenCalledWith(REPO_PATH, FILE_PATH)
    expect(opener.error.value).toBeNull()
  })

  it('records a refusal from either command and clears it on the next success', async () => {
    openWorkdirFile.mockResolvedValue({ status: 'error', error: refusal })
    revealWorkdirFile.mockResolvedValue({ status: 'error', error: refusal })
    const opener = useWorkdirFileOpener()
    await opener.open(REPO_PATH, '../outside.ts')
    expect(opener.error.value).toEqual(refusal)
    openWorkdirFile.mockResolvedValue({ status: 'ok', data: null })
    await opener.open(REPO_PATH, FILE_PATH)
    expect(opener.error.value).toBeNull()
    await opener.reveal(REPO_PATH, '../outside.ts')
    expect(opener.error.value).toEqual(refusal)
  })

  it('records rejected IPC calls as IpcErrors for both actions', async () => {
    const opener = useWorkdirFileOpener()
    openWorkdirFile.mockRejectedValueOnce(new Error('open bridge disconnected'))
    revealWorkdirFile.mockRejectedValueOnce(new Error('reveal bridge disconnected'))

    await opener.open(REPO_PATH, FILE_PATH)
    expect(opener.error.value).toEqual({ code: 'ipc', message: 'open bridge disconnected' })

    await opener.reveal(REPO_PATH, FILE_PATH)
    expect(opener.error.value).toEqual({ code: 'ipc', message: 'reveal bridge disconnected' })
  })

  it('publishes one opener failure from the action path', async () => {
    let complete!: (result: unknown) => void
    openWorkdirFile.mockReturnValue(new Promise(resolve => { complete = resolve }))
    const opener = useWorkdirFileOpener(REPOSITORY_STATUS_COPY.heading)

    const opening = opener.open(REPO_PATH, FILE_PATH)
    expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    complete({ status: 'error', error: refusal })
    await opening

    expect(opener.error.value).toEqual(refusal)
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe(refusal.code)
  })

  it.each(['open', 'reveal'] as const)('retries a busy %s operation within its Background task', async action => {
    vi.useFakeTimers()
    try {
      const command = action === 'open' ? openWorkdirFile : revealWorkdirFile
      if (action === 'open') command.mockResolvedValueOnce({ status: 'error',
        error: { code: INDEX_BUSY_ERROR_CODE, message: 'Workers busy' } })
      else command.mockRejectedValueOnce({ ipcError: {
        code: TRANSIENT_ERROR_CODE.schedulerSaturated, message: 'Workers busy',
      } })
      command.mockResolvedValueOnce({ status: 'ok', data: null })
      const opener = useWorkdirFileOpener(REPOSITORY_STATUS_COPY.heading)
      const operation = opener[action](REPO_PATH, FILE_PATH)
      await vi.advanceTimersByTimeAsync(0)
      expect(command).toHaveBeenCalledTimes(1)
      expect(useBackgroundTasksStore().tasks).toHaveLength(1)
      expect(useBackgroundTasksStore().tasks).toMatchObject([{ phase: 'queued' }])
      expect(useMessagesStore().items).toHaveLength(0)

      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      await operation
      expect(command).toHaveBeenCalledTimes(2)
      expect(opener.error.value).toBeNull()
      expect(useBackgroundTasksStore().tasks).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('stops retrying a busy file operation after its Background task is cancelled', async () => {
    vi.useFakeTimers()
    try {
      openWorkdirFile.mockResolvedValue({ status: 'error',
        error: { code: INDEX_BUSY_ERROR_CODE, message: 'Workers busy' } })
      const opener = useWorkdirFileOpener(REPOSITORY_STATUS_COPY.heading)
      const operation = opener.open(REPO_PATH, FILE_PATH)
      await vi.advanceTimersByTimeAsync(0)
      const tasks = useBackgroundTasksStore()
      expect(tasks.tasks).toHaveLength(1)
      const id = tasks.tasks[0]?.id
      expect(id).toBeDefined()
      if (id !== undefined) tasks.cancel(id)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      await operation
      expect(openWorkdirFile).toHaveBeenCalledTimes(1)
      expect(opener.error.value).toBeNull()
      expect(tasks.tasks).toHaveLength(0)
      expect(tasks.failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })
})
