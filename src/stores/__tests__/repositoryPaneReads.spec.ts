import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { transientRetryDelayMs } from '@/utils/ipcError'
import { IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { useStacksStore } from '@/stores/stacks'
import type { DiffFile, DiffFileSummary, IpcError, Result, Stack, StackProviderProjection } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listDiffFiles: vi.fn(),
  getJobProgress: vi.fn(),
  getWorktreeWipDiff: vi.fn(),
  getStackProviderProjection: vi.fn(),
}))

vi.mock('@/types/generated/bindings', () => ({ commands }))

beforeEach(() => {
  setActivePinia(createPinia())
  Object.values(commands).forEach(command => command.mockReset())
})

describe('repository pane read actions', () => {
  it('abandons a superseded file list without a failure message', async () => {
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: {
      code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'superseded file list',
    } })
    const result = await useRepositoryStore().listDiffFiles('/repo', { kind: 'indexToHead' })
    expect(result.status).toBe('error')
    expect(commands.listDiffFiles).toHaveBeenCalledOnce()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('reports a file-list cancellation that this task did not request', async () => {
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: {
      code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'requested by user',
    } })
    const result = await useRepositoryStore().listDiffFiles('/repo', { kind: 'indexToHead' })
    expect(result.status).toBe('error')
    expect(commands.listDiffFiles).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('forwards diff summary reads through the repository store', async () => {
    const response: Result<DiffFileSummary[], IpcError> = { status: 'ok', data: [] }
    commands.listDiffFiles.mockResolvedValue(response)

    const result = await useRepositoryStore().listDiffFiles('/repo', { kind: 'indexToHead' })

    expect(result).toBe(response)
    expect(commands.listDiffFiles).toHaveBeenCalledWith('/repo', { kind: 'indexToHead' }, expect.objectContaining({ queryKey: expect.any(String) }))
  })

  it('shows diff summary progress while the Background job is pending', async () => {
    let complete!: (result: Result<DiffFileSummary[], IpcError>) => void
    commands.listDiffFiles.mockReturnValue(new Promise<Result<DiffFileSummary[], IpcError>>(resolve => {
      complete = resolve
    }))
    commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 1, totalUnits: 2,
    } }))
    const request = useRepositoryStore().listDiffFiles('/repo', { kind: 'indexToHead' })
    await vi.waitFor(() => expect(commands.listDiffFiles).toHaveBeenCalledOnce())
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
    await vi.waitFor(() => expect(tasks.tasks.find(task => task.kind === 'diff')?.progress)
      .toEqual({ completed: 1, total: 2 }), { interval: BACKGROUND_TASK_JOB_POLL_MS })
    expect(commands.getJobProgress).toHaveBeenCalled()
    complete({ status: 'ok', data: [] })
    await request
    expect(tasks.tasks.filter(task => task.kind === 'diff')).toHaveLength(0)
  })

  it('forwards worktree WIP reads through the repository store', async () => {
    const response: Result<DiffFile[], IpcError> = { status: 'ok', data: [] }
    commands.getWorktreeWipDiff.mockResolvedValue(response)

    const result = await useRepositoryStore().getWorktreeWipDiff('/repo-linked', 'main')

    expect(result).toBe(response)
    expect(commands.getWorktreeWipDiff).toHaveBeenCalledWith('/repo-linked', 'main',
      expect.objectContaining({ queryKey: expect.any(String), sequence: expect.any(Number) }))
  })

  it('keeps the WIP diff job in Background jobs until its IPC result completes', async () => {
    let complete!: (result: Result<DiffFile[], IpcError>) => void
    commands.getWorktreeWipDiff.mockReturnValue(new Promise<Result<DiffFile[], IpcError>>(resolve => {
      complete = resolve
    }))
    commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null,
    } }))
    const request = useRepositoryStore().getWorktreeWipDiff('/repo-linked', 'main')
    await vi.waitFor(() => expect(commands.getWorktreeWipDiff).toHaveBeenCalledOnce())
    const job = commands.getWorktreeWipDiff.mock.calls[0]?.[2]
    expect(job).toEqual({ queryKey: expect.any(String), sequence: expect.any(Number) })
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.filter(task => task.job?.queryKey === job.queryKey
      && task.job?.sequence === job.sequence)).toHaveLength(1)
    await vi.waitFor(() => expect(tasks.running.filter(task => task.job?.queryKey === job.queryKey
      && task.job?.sequence === job.sequence)).toHaveLength(1),
    { interval: BACKGROUND_TASK_JOB_POLL_MS })
    expect(commands.getJobProgress).toHaveBeenCalledWith(job)
    complete({ status: 'ok', data: [] })
    await request
    expect(tasks.tasks.filter(task => task.job?.queryKey === job.queryKey
      && task.job?.sequence === job.sequence)).toHaveLength(0)
  })

  it('retries a direct busy WIP diff past the read bound while job lookup is absent', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'setInterval'] })
    try {
      const busy = { status: 'error', error: { code: 'scheduler_saturated', message: 'Workers busy' } }
      const ready: Result<DiffFile[], IpcError> = { status: 'ok', data: [] }
      let attempts = 0
      commands.getWorktreeWipDiff.mockImplementation(async () => attempts++ < TRANSIENT_READ_RETRY.attempts + 1 ? busy : ready)
      commands.getJobProgress.mockResolvedValue({ status: 'error', error: { code: 'job_not_found', message: 'Job not registered' } })
      const request = useRepositoryStore().getWorktreeWipDiff('/repo-linked', 'main')
      await vi.advanceTimersByTimeAsync(0)
      for (let attempt = 1; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
        await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
      }
      expect(commands.getWorktreeWipDiff).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(transientRetryDelayMs(TRANSIENT_READ_RETRY.attempts)
        + transientRetryDelayMs(TRANSIENT_READ_RETRY.attempts + 1))
      expect(await request).toEqual(ready)
      expect(commands.getWorktreeWipDiff).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 2)
      expect(commands.getJobProgress).toHaveBeenCalled()
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('abandons a direct busy WIP diff when its owner expires', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'setInterval'] })
    try {
      commands.getWorktreeWipDiff.mockResolvedValue({ status: 'error', error: {
        code: 'scheduler_saturated', message: 'Workers busy',
      } })
      let current = true
      const request = useRepositoryStore().getWorktreeWipDiff('/repo-linked', 'main', () => current)
      await vi.advanceTimersByTimeAsync(0)
      expect(commands.getWorktreeWipDiff).toHaveBeenCalledTimes(1)
      current = false
      await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
      expect(await request).toMatchObject({ status: 'error', error: { code: IPC_JOB_SUPERSEDED_ERROR_CODE } })
      expect(commands.getWorktreeWipDiff).toHaveBeenCalledTimes(1)
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('validates stack provider projection reads in the stacks store', async () => {
    const projection: StackProviderProjection = {
      stackId: 'stack', nativeChildByBranch: {}, nativeChains: [], baseChains: [],
      changeRequestBases: [], unprojectedEdges: [], rejectedOverrides: [],
    }
    const stack = { id: 'stack' } as Stack
    commands.getStackProviderProjection.mockResolvedValue({ status: 'ok', data: projection })

    const result = await useStacksStore().getStackProviderProjection('/repo', stack, () => true)

    expect(result).toBe(projection)
    expect(commands.getStackProviderProjection).toHaveBeenCalledWith('/repo', stack)
    expect(useMessagesStore().items).toHaveLength(0)
  })
})
