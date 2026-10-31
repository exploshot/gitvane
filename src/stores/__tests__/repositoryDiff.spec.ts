import { installLazyFileResponses } from '@/stores/__tests__/lazyDiffFixtures'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises } from '@vue/test-utils'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { DIFF_COPY } from '@/constants/diff'
import { REPOSITORY_REFRESH, TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { transientRetryDelayMs } from '@/utils/ipcError'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import type { DiffFile, IpcError, Result } from '@/types/generated/bindings'

const { listDiffFiles, getDiffFile, getRepositoryChangeToken, getJobProgress, issueJobSequence, cancelJob } = vi.hoisted(() => ({
  listDiffFiles: vi.fn(), getDiffFile: vi.fn(), getRepositoryChangeToken: vi.fn(), getJobProgress: vi.fn(),
  issueJobSequence: vi.fn(), cancelJob: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({
  commands: {
    listDiffFiles, getDiffFile, getRepositoryChangeToken, getJobProgress, issueJobSequence, cancelJob,
    getCommitGraph: vi.fn().mockResolvedValue({ status: 'ok', data: { nodes: [], layout: [] } }),
    listBranches: vi.fn().mockResolvedValue({ status: 'ok', data: [] }),
    getRepositoryStatus: vi.fn().mockResolvedValue({ status: 'ok', data: { head: null, headSha: null, detached: false, entries: [] } }),
  },
}))

const CHANGE_TOKEN = 'a'.repeat(40)

function deferred() {
  let resolve!: (result: Result<DiffFile[], IpcError>) => void
  let reject!: (reason: Error) => void
  const promise = new Promise<Result<DiffFile[], IpcError>>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise
    reject = rejectPromise
  })
  return { promise, resolve, reject }
}

const TEST_TAB_ID = 'repository-test-tab'

beforeEach(() => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  listDiffFiles.mockReset()
  getDiffFile.mockReset()
  getJobProgress.mockReset().mockImplementation(async job => ({ status: 'ok', data: {
    job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null,
  } }))
  let sequence = 0
  issueJobSequence.mockReset().mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
  cancelJob.mockReset().mockResolvedValue({ status: 'ok', data: {} })
  installLazyFileResponses(listDiffFiles, getDiffFile)
  getRepositoryChangeToken.mockReset().mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  localStorage.clear()
})
afterEach(() => vi.useRealTimers())

describe('repository diff slice', () => {
  it('keeps a saturated diff listing loading without a Message beyond the old retry budget', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    const saturated = { code: 'scheduler_saturated', message: 'scheduler saturated' }
    const saturatedResponses = TRANSIENT_READ_RETRY.attempts * 4
    for (let index = 0; index < saturatedResponses; index += 1) {
      listDiffFiles.mockResolvedValueOnce({ status: 'error', error: saturated })
    }
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [] })
    const loading = store.loadDiff()
    await flushPromises()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    for (let attempt = 1; attempt <= saturatedResponses; attempt += 1) {
      expect(store.diffLoadState).toBe('loading')
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
      await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
      expect(listDiffFiles).toHaveBeenCalledTimes(attempt + 1)
      expect(useMessagesStore().items).toHaveLength(0)
    }
    await loading
    const jobs = listDiffFiles.mock.calls.map(([, , job]) => job.sequence)
    expect(new Set(jobs).size).toBe(saturatedResponses + 1)
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffError).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('recovers a saturated diff listing inside its queued task', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    listDiffFiles.mockResolvedValueOnce({ status: 'error', error: {
      code: 'scheduler_saturated', message: 'scheduler saturated',
    } }).mockResolvedValueOnce({ status: 'ok', data: [] })
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    const loading = store.loadDiff()
    await flushPromises()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
    await loading
    expect(listDiffFiles).toHaveBeenCalledTimes(2)
    expect(listDiffFiles.mock.calls[0]?.[2].sequence).not.toBe(listDiffFiles.mock.calls[1]?.[2].sequence)
    expect(store.diffLoadState).toBe('ready')
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps a saturated workbench diff list waiting with a new job per attempt until it loads', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const saturated = { code: 'scheduler_saturated', message: 'scheduler saturated' }
    const saturatedResponses = TRANSIENT_READ_RETRY.attempts * 4
    for (let index = 0; index < saturatedResponses; index += 1) {
      listDiffFiles.mockResolvedValueOnce({ status: 'error', error: saturated })
    }
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [] })
    const loading = useRepositoryStore().listDiffFiles('/repo', { kind: 'workdirToIndex' })
    await flushPromises()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    for (let attempt = 1; attempt <= saturatedResponses; attempt += 1) {
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
      await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
      expect(listDiffFiles).toHaveBeenCalledTimes(attempt + 1)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    }
    expect(await loading).toEqual({ status: 'ok', data: [] })
    const jobs = listDiffFiles.mock.calls.map(([, , job]) => job.sequence)
    expect(jobs).toHaveLength(saturatedResponses + 1)
    expect(new Set(jobs).size).toBe(jobs.length)
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('settles a cancelled saturated diff list wait as cancelled without a failure', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    listDiffFiles.mockResolvedValue({ status: 'error', error: { code: 'scheduler_saturated', message: 'scheduler saturated' } })
    const loading = useRepositoryStore().listDiffFiles('/repo', { kind: 'workdirToIndex' })
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    const waiting = tasks.tasks.filter(task => task.kind === 'diff')
    expect(waiting).toHaveLength(1)
    tasks.cancel(waiting[0]!.id)
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
    expect((await loading).status).toBe('error')
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(tasks.tasks.filter(task => task.kind === 'diff')).toMatchObject([{ outcome: 'cancelled' }])
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['error result', 'rejected promise'] as const)('retries a saturated selected-file read delivered as %s without a Message', async delivery => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    const saturated = { code: 'scheduler_saturated', message: 'scheduler saturated' }
    if (delivery === 'error result') getDiffFile.mockResolvedValueOnce({ status: 'error', error: saturated })
    else getDiffFile.mockRejectedValueOnce(saturated)
    await store.loadDiff()
    expect(getDiffFile).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    await flushPromises()
    expect(getDiffFile).toHaveBeenCalledTimes(2)
    expect(getDiffFile.mock.calls[0]?.[3].sequence).not.toBe(getDiffFile.mock.calls[1]?.[3].sequence)
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffFiles).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each([
    [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'result'],
    [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'rejection'],
    [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'result'],
    [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'rejection'],
  ] as const)('recovers a selected-file %s %s after the short retry window without a Message', async (code, delivery) => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    const changed = { code, message: 'Repository changed on disk' }
    for (let attempt = 0; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      if (delivery === 'result') getDiffFile.mockResolvedValueOnce({ status: 'error', error: changed })
      else getDiffFile.mockRejectedValueOnce(changed)
    }
    const loading = store.loadDiff()
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1) + transientRetryDelayMs(2))
    await loading
    expect(getDiffFile).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(store.diffLoadState).toBe('idle')
    expect(store.diffError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    await flushPromises()
    expect(getDiffFile).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffFiles).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('shows per-file diff progress before the listing completes', async () => {
    const pending = deferred()
    listDiffFiles.mockReturnValueOnce(pending.promise)
    const store = useRepositoryStore()
    const tasks = useBackgroundTasksStore()
    const submitted = vi.spyOn(tasks, 'submitted')
    getJobProgress
      .mockResolvedValueOnce({ status: 'error', error: { code: 'job_not_found', message: 'Pending' } })
      .mockImplementation(async job => ({ status: 'ok', data: {
        job, phase: { kind: 'running' }, completedUnits: 1, totalUnits: 2,
      } }))
    store.repoPath = '/repo'
    const request = store.loadDiff()
    await flushPromises()
    expect(tasks.tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS * 3))
    expect(submitted).toHaveBeenCalledOnce()
    expect(getJobProgress).toHaveBeenCalled()
    expect(tasks.tasks.find(task => task.kind === 'diff')?.progress).toEqual({ completed: 1, total: 2 })
    pending.resolve({ status: 'ok', data: [] })
    await request
    expect(tasks.tasks.filter(task => task.kind === 'diff')).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('registers and settles one task for a selected commit diff', async () => {
    const pending = deferred()
    listDiffFiles.mockReturnValueOnce(pending.promise)
    const store = useRepositoryStore()
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    const submitted = vi.spyOn(tasks, 'submitted')
    store.repoPath = '/repo'
    store.commitGraph = [childCommit]
    store.selectedSha = childCommit.sha
    const request = store.loadCommitDiff()
    await flushPromises()
    const diffTasks = () => tasks.tasks.filter(task => task.kind === 'diff')
    expect(diffTasks()).toHaveLength(1)
    const taskId = diffTasks()[0]?.id
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS))
    expect(submitted).toHaveBeenCalledWith(taskId, expect.objectContaining({ queryKey: expect.any(String) }),
      expect.any(Function))
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS * 2))
    expect(getJobProgress).toHaveBeenCalled()
    pending.resolve({ status: 'ok', data: [] })
    await request
    expect(begin.mock.calls.filter(([start]) => start.kind === 'diff')).toHaveLength(1)
    expect(settle).toHaveBeenCalledTimes(1)
    expect(settle).toHaveBeenCalledWith(taskId)
    expect(diffTasks()).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(taskId).toBeDefined()
  })

  it.each(['success', 'error', 'rejection'] as const)('starts a newer request before stale %s settles', async (outcome) => {
    const older = deferred()
    const newer = deferred()
    listDiffFiles.mockReturnValueOnce(older.promise).mockReturnValueOnce(newer.promise)
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    const oldRequest = store.loadDiff()
    await flushPromises()
    store.setDiffTarget({ kind: 'indexToHead' })
    const newRequest = store.loadDiff()
    await flushPromises()
    const currentFile = { ...diffFile, newPath: 'current.ts' }
    newer.resolve({ status: 'ok', data: [currentFile] })
    expect(listDiffFiles).toHaveBeenCalledTimes(2)
    if (outcome === 'success') older.resolve({ status: 'ok', data: [diffFile] })
    else if (outcome === 'error') older.resolve({ status: 'error', error: { code: 'diff', message: 'stale' } })
    else older.reject(new Error('stale transport'))
    await Promise.all([oldRequest, newRequest])
    expect(listDiffFiles).toHaveBeenCalledTimes(2)
    expect(store.diffFiles.length).toBeGreaterThan(0)
    expect(store.diffFiles).toEqual([currentFile])
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffError).toBeNull()
    expect(store.diffTarget).toEqual({ kind: 'indexToHead' })
  })

  it('invalidates a pending diff when the repository changes', async () => {
    const pending = deferred()
    listDiffFiles.mockReturnValueOnce(pending.promise)
    const store = useRepositoryStore()
    store.repoPath = '/old'
    const request = store.loadDiff()
    await flushPromises()
    await store.loadRepository('/new')
    pending.resolve({ status: 'ok', data: [diffFile] })
    await request
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(store.repoPath).toBe('/new')
    expect(store.diffLoadState).toBe('idle')
    expect(store.diffFiles).toHaveLength(0)
  })

  it('invalidates a pending diff when the target changes without a new request', async () => {
    const pending = deferred()
    listDiffFiles.mockReturnValueOnce(pending.promise)
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    const request = store.loadDiff()
    await flushPromises()
    store.setDiffTarget({ kind: 'treeToTree', oldSha: 'old', newSha: 'new' })
    pending.resolve({ status: 'ok', data: [diffFile] })
    await request
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(store.diffLoadState).toBe('idle')
    expect(store.diffFiles).toHaveLength(0)
  })

  it('surfaces transport rejection as a typed error', async () => {
    listDiffFiles.mockRejectedValue(new Error('Disconnected'))
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError).toEqual({ code: 'ipc', message: 'Disconnected' })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it.each([
    { ...diffFile, status: 'unknown' },
    { ...diffFile, hunks: [{ header: 'bad' }] },
  ])('rejects malformed diff DTOs: %j', async (invalidFile) => {
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [invalidFile] })
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError?.code).toBe('validation')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it('publishes a failed diff listing response once', async () => {
    listDiffFiles.mockResolvedValue({ status: 'error', error: { code: 'diff', message: 'Unavailable' } })
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(store.diffError).toEqual({ code: 'diff', message: 'Unavailable' })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it('publishes an unknown selected-file failure once', async () => {
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    await store.selectDiffPath('missing.ts')
    expect(store.diffError).toEqual({ code: 'validation', message: expect.any(String) })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it('rejects a comparison without a repository', async () => {
    const store = useRepositoryStore()
    await store.loadDiff()
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError?.message).toBe(DIFF_COPY.noRepository)
    expect(listDiffFiles).not.toHaveBeenCalled()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it('rejects blank commit SHA inputs without invoking IPC', async () => {
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    store.setDiffTarget({ kind: 'treeToTree', oldSha: ' ', newSha: 'new' })
    await store.loadDiff()
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError?.message).toBe(DIFF_COPY.invalidTarget)
    expect(listDiffFiles).not.toHaveBeenCalled()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })
})
