import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { transientRetryDelayMs } from '@/utils/ipcError'

const commands = vi.hoisted(() => ({
  getFileBlame: vi.fn(), getFileHistory: vi.fn(), issueJobSequence: vi.fn(), cancelJob: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useFileInspectionStore } = await import('@/stores/fileInspection')
const { useBackgroundTasksStore } = await import('@/stores/backgroundTasks')
const { useMessagesStore } = await import('@/stores/messages')

beforeEach(() => {
  vi.resetAllMocks()
  commands.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: {} })
  setActivePinia(createPinia())
})
afterEach(() => vi.useRealTimers())

it.each(['result', 'rejection'] as const)('keeps a %s busy file read queued until it succeeds', async kind => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const busy = { code: 'scheduler_saturated', message: 'Workers busy' }
  const busyResponses = TRANSIENT_READ_RETRY.attempts * 2
  commands.getFileHistory.mockImplementation(async () => {
    if (commands.getFileHistory.mock.calls.length > busyResponses) return { status: 'ok', data: [] }
    if (kind === 'rejection') throw busy
    return { status: 'error', error: busy }
  })
  const read = useFileInspectionStore().readHistory('/repo', 'src/file.ts', 'a'.repeat(40))
  await flushPromises()
  expect(commands.getFileHistory).toHaveBeenCalledOnce()
  expect(useBackgroundTasksStore().tasks).toMatchObject([{ phase: 'queued' }])
  for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
    expect(commands.getFileHistory).toHaveBeenCalledTimes(attempt + 1)
    expect(useBackgroundTasksStore().tasks).toHaveLength(attempt < busyResponses ? 1 : 0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  }
  expect(await read.result).toEqual({ kind: 'ready', data: [] })
})

it('stops a queued file read after cancellation', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  commands.getFileHistory.mockResolvedValue({ status: 'error', error: { code: 'busy', message: 'Workers busy' } })
  const read = useFileInspectionStore().readHistory('/repo', 'src/file.ts', 'a'.repeat(40))
  await flushPromises()
  read.cancel()
  await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
  expect(await read.result).toEqual({ kind: 'superseded' })
  expect(commands.getFileHistory).toHaveBeenCalledOnce()
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('publishes a real file read failure after a busy response', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  commands.getFileHistory.mockResolvedValueOnce({ status: 'error', error: { code: 'busy', message: 'Workers busy' } })
    .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'History unavailable' } })
  const read = useFileInspectionStore().readHistory('/repo', 'src/file.ts', 'a'.repeat(40))
  await flushPromises()
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
  expect(await read.result).toEqual({ kind: 'failed', message: 'History unavailable' })
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  expect(useMessagesStore().items).toMatchObject([{ text: 'History unavailable', count: 1 }])
})

it.each(['returned', 'rejected'] as const)('abandons a %s superseded blame read without a failure', async outcome => {
  const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older blame job was superseded' }
  if (outcome === 'returned') commands.getFileBlame.mockResolvedValue({ status: 'error', error: failure })
  else commands.getFileBlame.mockRejectedValue(failure)

  const read = useFileInspectionStore().readBlame('/repo', 'src/file.ts', 'a'.repeat(40))
  expect(await read.result).toEqual({ kind: 'superseded' })
  expect(commands.getFileBlame).toHaveBeenCalledOnce()
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})
