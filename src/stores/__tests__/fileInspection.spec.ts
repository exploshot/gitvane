import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'

import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'

const commands = vi.hoisted(() => ({
  getFileBlame: vi.fn(), issueJobSequence: vi.fn(), cancelJob: vi.fn(),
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
