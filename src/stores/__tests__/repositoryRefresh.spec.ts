import { graphData } from '@/tests/support/graphData'
import { clearGraphPins, seedGraphPin } from '@/composables/graphPin'
import { installLazyFileResponses } from '@/stores/__tests__/lazyDiffFixtures'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises } from '@vue/test-utils'
import { effectScope, markRaw } from 'vue'

import { childCommit, rootCommit, makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { SHELL_COPY } from '@/constants/copy'
import { IPC_CONTRACT_COPY } from '@/constants/ipcContract'
import { INDEX_BUSY_ERROR_CODE } from '@/constants/indexedHistory'
import { PULL_REFUSAL_COPY, REPOSITORY_COMMAND_COMPLETION, REPOSITORY_COMMAND_LOCK } from '@/constants/repositoryCommands'
import { READ_LANE, REPOSITORY_REFRESH, TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useGraphPages } from '@/composables/useGraphPages'
import { workingListScope } from '@/composables/useDiffTarget'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import { transientRetryDelayMs } from '@/utils/ipcError'
import type { IpcError, JobId, RepositoryStatus, Result, Worktree } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), getCommitGraphPage: vi.fn(), getCommitGraphRefsPage: vi.fn(), cancelJob: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(),
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), getWorktreeStates: vi.fn(), listDiffFiles: vi.fn(), getDiffFile: vi.fn(), stageFile: vi.fn(),
  issueJobSequence: vi.fn(), getJobProgress: vi.fn(), pullBranch: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const repoPath = '/repo'
const current: Worktree = { path: repoPath, branchName: 'main', headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }
const linked: Worktree = { ...current, path: '/linked', branchName: 'feature' }
const dirty: RepositoryStatus = { head: 'main', headSha: rootCommit.sha, detached: false, entries: [{ path: 'source.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' }] }
const clean: RepositoryStatus = { ...dirty, headSha: childCommit.sha, entries: [] }

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => { resolve = done })
  return { promise, resolve }
}

const TEST_TAB_ID = 'repository-test-tab'

let jobSequence = 0

beforeEach(() => {
  clearGraphPins()
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  vi.resetAllMocks()
  jobSequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: { job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null } }))
  installLazyFileResponses(commands.listDiffFiles, commands.getDiffFile)
  localStorage.clear()
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit, rootCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: clean })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: childCommit.sha })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [current, linked] })
  commands.getWorktreeState.mockImplementation(async (_repo: string, path: string) => {
    const worktree = [current, linked].find(value => value.path === path)
    if (worktree === undefined) throw new Error('Unknown fixture worktree')
    return { status: 'ok', data: { worktree, cleanupRecovery: [], isCurrent: path === repoPath, status: clean } }
  })
  commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => ({
    status: 'ok', data: paths.map(path => {
      const worktree = [current, linked].find(value => value.path === path)
      if (worktree === undefined) throw new Error('Unknown fixture worktree')
      return { path, state: { worktree, cleanupRecovery: [], isCurrent: path === repoPath, status: clean }, error: null }
    }),
  }))
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
})
afterEach(() => { vi.useRealTimers() })

function ready() {
  const store = useRepositoryStore()
  store.$patch({ repoPath, loadState: 'ready', commitGraph: [rootCommit], branches: [makeBranch('main', rootCommit.sha)], status: dirty,
    selectedSha: rootCommit.sha, selectedPath: 'after.ts', commitDiffLoadState: 'ready', commitDiffFiles: markRaw([diffFile]),
    worktreeLoadState: 'ready', worktreeRows: [{ worktree: linked, state: { worktree: linked, cleanupRecovery: [], isCurrent: false, status: dirty }, error: null }],
  })
  return store
}

const refreshCommands = [
  'getRepositoryChangeToken', 'listBranches', 'getRepositoryStatus', 'listWorktrees', 'getCommitGraph', 'getWorktreeStates',
] as const

describe('repository refresh reconciliation', () => {
  it('has refresh IPC coverage', () => {
    expect(new Set(refreshCommands).size).toBeGreaterThan(0)
  })

  it('owns a refused pull outcome and its failed Background job', async () => {
    const store = ready()
    commands.pullBranch.mockResolvedValue({ status: 'ok', data: {
      branchName: 'main', remoteName: 'origin', upstreamRef: 'refs/remotes/origin/main',
      previousOid: childCommit.sha, targetOid: rootCommit.sha, headOid: childCommit.sha,
      status: 'refused', refusalReason: 'diverged', rebase: null,
    } })

    const result = await store.pullRepositoryBranch(repoPath, 'fastForwardOnly',
      { queryKey: 'pull-test', sequence: 1 }, vi.fn(), { available: () => true, run: vi.fn() })

    expect(result.status).toBe('ok')
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useBackgroundTasksStore().failures).toMatchObject([{ kind: 'pull', message: PULL_REFUSAL_COPY.diverged }])
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{ text: PULL_REFUSAL_COPY.diverged, count: 1 }])
  })

  it('waits for repository status submission before polling its refresh job', async () => {
    const store = ready()
    const tasks = useBackgroundTasksStore()
    const submitted = vi.spyOn(tasks, 'submitted')
    const pending = deferred<Result<RepositoryStatus, IpcError>>()
    commands.getRepositoryStatus.mockReturnValueOnce(pending.promise)
    const refresh = store.refreshRepository()
    await flushPromises()
    expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS))
    expect(submitted).not.toHaveBeenCalled()
    expect(commands.getJobProgress).not.toHaveBeenCalled()
    pending.resolve({ status: 'ok', data: clean })
    await refresh
    expect(submitted).toHaveBeenCalledOnce()
  })

  it('submits the refresh status job after worktree and graph reads complete', async () => {
    const store = ready()
    const submitted = vi.spyOn(useBackgroundTasksStore(), 'submitted')
    const worktrees = deferred<Result<unknown[], IpcError>>()
    const graph = deferred<Result<ReturnType<typeof graphData>, IpcError>>()
    commands.getWorktreeStates.mockReturnValueOnce(worktrees.promise)
    commands.getCommitGraph.mockReturnValueOnce(graph.promise)
    const refresh = store.refreshRepository()
    await flushPromises()
    expect(commands.getWorktreeStates).toHaveBeenCalledOnce()
    expect(submitted).not.toHaveBeenCalled()
    worktrees.resolve({ status: 'ok', data: [{ path: linked.path,
      state: { worktree: linked, cleanupRecovery: [], isCurrent: false, status: clean }, error: null }] })
    await flushPromises()
    expect(commands.getCommitGraph).toHaveBeenCalledOnce()
    expect(submitted).not.toHaveBeenCalled()
    graph.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    expect(await refresh).toBe(true)
    expect(submitted).toHaveBeenCalledOnce()
  })

  it('waits for staging status submission before starting its poll timer', async () => {
    const store = ready()
    const tasks = useBackgroundTasksStore()
    const submitted = vi.spyOn(tasks, 'submitted')
    const pending = deferred<Result<RepositoryStatus, IpcError>>()
    commands.getRepositoryStatus.mockReturnValueOnce(pending.promise)
    const refresh = store.refreshStagingStatus()
    await flushPromises()
    expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS))
    expect(submitted).not.toHaveBeenCalled()
    expect(commands.getJobProgress).not.toHaveBeenCalled()
    pending.resolve({ status: 'ok', data: clean })
    await refresh
    expect(submitted).toHaveBeenCalledOnce()
  })

  it('reissues the staging status job after a busy scheduler response', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const submitted = new Set<number>()
    const busy: IpcError = { code: 'scheduler_saturated', message: 'Status scheduler full' }
    commands.getRepositoryStatus.mockImplementation(async (_path: string, job: JobId | null) => {
      if (job === null || submitted.has(job.sequence)) return { status: 'error', error: {
        code: 'ipc', message: 'job identity has already been submitted',
      } }
      submitted.add(job.sequence)
      return submitted.size === 1 ? { status: 'error', error: busy } : { status: 'ok', data: clean }
    })

    const refresh = store.refreshStagingStatus()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    await refresh

    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(2)
    expect(submitted.size).toBe(2)
    expect(store.status).toEqual(clean)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

  it('keeps staging status queued beyond the short transient retry window', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const busy: IpcError = { code: 'repository_scope_busy', message: 'Repository is busy.' }
    const attempts = TRANSIENT_READ_RETRY.attempts + 1
    commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: clean })
    for (let attempt = 0; attempt < attempts; attempt += 1) {
      commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'error', error: busy })
    }

    const refresh = store.refreshStagingStatus()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs * attempts)
    await refresh

    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(attempts + 1)
    expect(store.status).toEqual(clean)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.failure?.code === busy.code)).toHaveLength(0)
  })

  it.each(refreshCommands)('marks the repository unavailable when refresh %s returns a missing path', async command => {
    const store = ready()
    const oldGraph = store.commitGraph
    const oldBranches = store.branches
    const oldStatus = store.status
    const oldRows = store.worktreeRows
    const failure: IpcError = { code: 'repository_path_unavailable', message: 'Repository path is unavailable.' }
    commands[command].mockResolvedValueOnce({ status: 'error', error: failure })

    expect(await store.refreshRepository()).toBe(false)
    expect(store.loadState).toBe('error')
    expect(store.error).toEqual(failure)
    expect(store.refreshState).toBe('error')
    expect(store.commitGraph).toBe(oldGraph)
    expect(store.branches).toBe(oldBranches)
    expect(store.status).toBe(oldStatus)
    expect(store.worktreeRows).toBe(oldRows)
    await Promise.resolve()
    const failures = useBackgroundTasksStore().failures
    expect(commands[command]).toHaveBeenCalled()
    expect(failures).toHaveLength(1)
    expect(failures[0]).toMatchObject({ kind: 'refresh', message: failure.message })
    expect(useMessagesStore().items.filter(item => item.failure?.code === failure.code)).toHaveLength(1)
  })

  it.each(refreshCommands)('waits for refresh %s after repeated metadata changes without losing the repository', async command => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const failure: IpcError = { code: 'repository_metadata_changed', message: 'The repository changed on disk; reopen it.' }
    commands[command]
      .mockResolvedValueOnce({ status: 'error', error: failure })
      .mockResolvedValueOnce({ status: 'error', error: failure })

    const refresh = store.refreshRepository()
    await vi.advanceTimersByTimeAsync(0)
    expect(commands[command]).toHaveBeenCalledTimes(1)
    expect(store.loadState).toBe('ready')
    expect(store.refreshState).toBe('loading')
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'refresh' && task.outcome === null)).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(commands[command]).toHaveBeenCalledTimes(2)
    expect(store.loadState).toBe('ready')
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(await refresh).toBe(true)
    expect(store.loadState).toBe('ready')
    expect(store.refreshState).toBe('ready')
    expect(store.refreshError).toBeNull()
    expect(useBackgroundTasksStore().failures.filter(entry => entry.kind === 'refresh')).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.text === failure.message)).toHaveLength(0)
  })

  it('stops identity retries after refresh cancellation without disabling the repository', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const failure: IpcError = { code: 'repository_identity_changed', message: 'Repository changed.' }
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'error', error: failure })

    const refresh = store.refreshRepository()
    await vi.advanceTimersByTimeAsync(0)
    expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
    store.cancelRepositoryRefresh()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)

    expect(await refresh).toBe(false)
    expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['repository_identity_changed', 'repository_metadata_changed'] as const)(
    'retries a rejected %s within the same refresh job', async code => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const store = ready()
      commands.getRepositoryStatus.mockRejectedValueOnce({ code, message: 'Repository changed.' })

      const refresh = store.refreshRepository()
      await vi.advanceTimersByTimeAsync(0)
      expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
      expect(store.loadState).toBe('ready')
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)

      expect(await refresh).toBe(true)
      expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(2)
      expect(store.refreshState).toBe('ready')
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    })

  it.each(['repository_identity_changed', 'repository_metadata_changed'] as const)(
    'keeps a persistent %s refresh race out of Messages after bounded retries', async code => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const store = ready()
      const failure: IpcError = { code, message: 'Repository changed.' }
      const oldGraph = store.commitGraph
      const oldBranches = store.branches
      const oldStatus = store.status
      commands.getRepositoryStatus.mockResolvedValue({ status: 'error', error: failure })

      const refresh = store.refreshRepository()
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs
        * REPOSITORY_REFRESH.identityRetryAttempts)
      expect(await refresh).toBe(false)
      await vi.advanceTimersByTimeAsync(0)

      expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(REPOSITORY_REFRESH.identityRetryAttempts)
      expect(store.refreshState).toBe('idle')
      expect(store.refreshError).toBeNull()
      expect(store.loadState).toBe('ready')
      expect(store.commitGraph).toBe(oldGraph)
      expect(store.branches).toBe(oldBranches)
      expect(store.status).toBe(oldStatus)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    })

  it.each(['repository_identity_changed', 'repository_metadata_changed'] as const)(
    'keeps a command refresh queued through an exhausted %s race', async code => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      const store = ready()
      const failure: IpcError = { code, message: 'Repository changed.' }
      let attempts = 0
      commands.getRepositoryStatus.mockImplementation(async () => {
        attempts += 1
        return attempts <= REPOSITORY_REFRESH.identityRetryAttempts
          ? { status: 'error', error: failure } : { status: 'ok', data: clean }
      })
      const applied = vi.fn()
      const completion = store.completeCommand(null, repoPath, store.refreshRevision, applied, () => true, false)
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs
        * (REPOSITORY_REFRESH.identityRetryAttempts + 1))

      expect(await completion).toBe(REPOSITORY_COMMAND_COMPLETION.completed)
      expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(REPOSITORY_REFRESH.identityRetryAttempts + 1)
      expect(applied).toHaveBeenCalledOnce()
      expect(store.refreshState).toBe('ready')
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    })

  it('waits through exhausted graph busy reads without publishing a failure', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const busy: IpcError = { code: INDEX_BUSY_ERROR_CODE, message: 'History workers are busy.' }
    commands.getCommitGraph.mockResolvedValueOnce({ status: 'error', error: busy })
      .mockResolvedValueOnce({ status: 'error', error: busy })
      .mockResolvedValueOnce({ status: 'error', error: busy })

    const refresh = store.refreshRepository()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(store.refreshState).toBe('loading')
    expect(store.commitGraph).toEqual([rootCommit])
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'refresh' && task.outcome === null)).toHaveLength(1)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(await refresh).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(4)
    expect(store.commitGraph).toEqual([childCommit, rootCommit])
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps a missing-path refresh failure when a concurrent status update changes its generation', async () => {
    const store = ready()
    const pending = deferred<Result<RepositoryStatus, IpcError>>()
    const failure: IpcError = { code: 'repository_path_unavailable', message: 'Repository path is unavailable.' }
    commands.getRepositoryStatus.mockReturnValueOnce(pending.promise)
    const refresh = store.refreshRepository()
    await vi.waitFor(() => expect(commands.getRepositoryStatus).toHaveBeenCalledOnce())
    store.statusGeneration += 1
    pending.resolve({ status: 'error', error: failure })

    expect(await refresh).toBe(false)
    expect(store.refreshError).toEqual(failure)
    expect(store.error).toEqual(failure)
    expect(store.loadState).toBe('error')
    await flushPromises()
    expect(useBackgroundTasksStore().failures.filter(entry => entry.kind === 'refresh')).toHaveLength(1)
    expect(useMessagesStore().items.filter(item => item.failure?.code === failure.code)).toHaveLength(1)
  })

  it('keeps refresh ready when a linked worktree grant fails after the repository status succeeds', async () => {
    const store = ready()
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Linked worktree grant failed.' }
    commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: refusal })

    expect(await store.refreshRepository()).toBe(true)

    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(2)
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.refreshState).toBe('ready')
    expect(store.worktreeRows.length).toBeGreaterThan(1)
    expect(store.worktreeRows.find(row => row.worktree.path === repoPath)?.state?.status).toEqual(clean)
    const linkedRows = store.worktreeRows.filter(row => row.worktree.path !== repoPath)
    expect(linkedRows.length).toBeGreaterThan(0)
    expect(linkedRows.every(row => row.state === null && row.error?.code === 'worktree'
      && row.error?.message === WORKTREE_COPY.unavailable)).toBe(true)
  })

  it('keeps a linked-state refresh pending beyond the old scope contention limit', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const busy: IpcError = { code: 'repository_scope_busy', message: 'Repository metadata is changing.' }
    const branches = store.branches
    const status = store.status
    const rows = store.worktreeRows
    const graph = store.commitGraph
    const statusGeneration = store.statusGeneration
    const worktreeGeneration = store.worktreeGeneration
    const contentionReads = TRANSIENT_READ_RETRY.attempts ** 2 + 1
    const contentionWindowMs = REPOSITORY_REFRESH.watchRetryInitialMs * TRANSIENT_READ_RETRY.attempts
      + TRANSIENT_READ_RETRY.initialDelayMs * (1 + TRANSIENT_READ_RETRY.multiplier) * TRANSIENT_READ_RETRY.attempts
    for (let attempt = 0; attempt < contentionReads; attempt += 1) {
      commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: busy })
    }
    const refresh = store.refreshRepository()
    await vi.advanceTimersByTimeAsync(contentionWindowMs)

    expect(commands.getWorktreeStates.mock.calls.length).toBeGreaterThan(TRANSIENT_READ_RETRY.attempts ** 2)
    expect(commands.getCommitGraph).not.toHaveBeenCalled()
    expect(store.branches).toBe(branches)
    expect(store.status).toBe(status)
    expect(store.worktreeRows).toBe(rows)
    expect(store.commitGraph).toBe(graph)
    expect(store.statusGeneration).toBe(statusGeneration)
    expect(store.worktreeGeneration).toBe(worktreeGeneration)
    expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state?.status).toEqual(dirty)
    expect(store.refreshRevision).toBe(0)
    expect(store.refreshState).toBe('loading')
    expect(store.refreshError).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.failure?.code === busy.code)).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(await refresh).toBe(true)
    expect(store.refreshState).toBe('ready')
    expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state?.status).toEqual(clean)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['result', 'rejection'] as const)('preserves the visible snapshot through extended graph contention via %s', async failure => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const busy: IpcError = { code: 'repository_scope_busy', message: 'Repository metadata is changing.' }
    const branches = store.branches
    const status = store.status
    const rows = store.worktreeRows
    const graph = store.commitGraph
    const statusGeneration = store.statusGeneration
    const worktreeGeneration = store.worktreeGeneration
    const contentionReads = TRANSIENT_READ_RETRY.attempts ** 2 + 1
    const contentionWindowMs = REPOSITORY_REFRESH.watchRetryInitialMs * TRANSIENT_READ_RETRY.attempts
      + TRANSIENT_READ_RETRY.initialDelayMs * (1 + TRANSIENT_READ_RETRY.multiplier) * TRANSIENT_READ_RETRY.attempts
    for (let attempt = 0; attempt < contentionReads; attempt += 1) {
      if (failure === 'result') commands.getCommitGraph.mockResolvedValueOnce({ status: 'error', error: busy })
      else commands.getCommitGraph.mockRejectedValueOnce(busy)
    }
    const refresh = store.refreshRepository()
    await vi.advanceTimersByTimeAsync(contentionWindowMs)

    expect(commands.getCommitGraph.mock.calls.length).toBeGreaterThan(TRANSIENT_READ_RETRY.attempts ** 2)
    expect(store.branches).toBe(branches)
    expect(store.status).toBe(status)
    expect(store.worktreeRows).toBe(rows)
    expect(store.commitGraph).toBe(graph)
    expect(store.statusGeneration).toBe(statusGeneration)
    expect(store.worktreeGeneration).toBe(worktreeGeneration)
    expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state?.status).toEqual(dirty)
    expect(store.refreshRevision).toBe(0)
    expect(store.refreshState).toBe('loading')
    expect(store.refreshError).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.failure?.code === busy.code)).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
    expect(await refresh).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(contentionReads + 1)
    expect(store.status).toEqual(clean)
    expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state?.status).toEqual(clean)
    expect(store.commitGraph.map(commit => commit.sha)).toEqual([childCommit.sha, rootCommit.sha])
  })

  it('settles a manual refresh after repository scope contention clears', async () => {
    const store = ready()
    const busy: IpcError = { code: 'repository_scope_busy', message: 'Repository metadata is changing.' }
    for (let attempt = 0; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      commands.getCommitGraph.mockResolvedValueOnce({ status: 'error', error: busy })
    }
    commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit, rootCommit]) })

    expect(await store.refreshRepository()).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(store.refreshState).toBe('ready')
    expect(store.commitGraph.map(commit => commit.sha)).toEqual([childCommit.sha, rootCommit.sha])
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['repository_scope_busy', 'scheduler_saturated'] as const)(
    'retries a %s worktree load without publishing a failure', async code => {
      vi.useFakeTimers()
      try {
        const store = ready()
        const busy: IpcError = { code, message: 'Repository metadata is changing.' }
        commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: busy })
          .mockResolvedValueOnce({ status: 'error', error: busy })
          .mockResolvedValueOnce({ status: 'error', error: busy })
        const load = store.loadWorktrees()
        await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
          * (1 + TRANSIENT_READ_RETRY.multiplier))
        await load

        expect(commands.getWorktreeStates).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
        expect(store.worktreeLoadState).toBe('ready')
        expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state?.status).toEqual(dirty)
        expect(store.worktreeError).toBeNull()
        expect(useBackgroundTasksStore().failures).toHaveLength(0)
        expect(useMessagesStore().items.filter(item => item.failure?.code === busy.code)).toHaveLength(0)

        await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
        expect(commands.getWorktreeStates).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
        expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state?.status).toEqual(clean)
        expect(useBackgroundTasksStore().failures).toHaveLength(0)
      } finally {
        vi.useRealTimers()
      }
    })

  it('retries saturated worktree reads while the initial repository load is pending', async () => {
    vi.useFakeTimers()
    try {
      const store = ready()
      store.$patch({ loadState: 'loading', worktreeLoadState: 'idle', worktreeRows: [] })
      const busy: IpcError = { code: 'scheduler_saturated', message: 'Workers busy' }
      for (let attempt = 0; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
        commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: busy })
      }
      const load = store.loadWorktrees()
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * (1 + TRANSIENT_READ_RETRY.multiplier))
      await load
      expect(store.worktreeRows).toHaveLength(0)
      expect(store.worktreeLoadState).toBe('idle')
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)

      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      expect(commands.getWorktreeStates).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
      expect(store.worktreeRows.length).toBeGreaterThan(0)
      expect(store.worktreeLoadState).toBe('ready')
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('retries a worktree identity race without publishing a failure', async () => {
    vi.useFakeTimers()
    try {
      const store = ready()
      const identity: IpcError = { code: 'repository_identity_changed', message: 'Repository changed.' }
      commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: identity })
      const load = store.loadWorktrees()
      await load

      expect(commands.getWorktreeStates).toHaveBeenCalledOnce()
      expect(store.worktreeLoadState).toBe('ready')
      expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state?.status).toEqual(dirty)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)

      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      expect(commands.getWorktreeStates).toHaveBeenCalledTimes(2)
      expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state?.status).toEqual(clean)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it.each(refreshCommands)('marks bindings unavailable when refresh %s rejects', async command => {
    const store = ready()
    commands[command].mockRejectedValueOnce(`unknown command ${command}`)

    expect(await store.refreshRepository()).toBe(false)
    expect(store.ipcContractState).toBe('bindings-out-of-date')
    expect(store.loadState).toBe('error')
    expect(store.error?.message).toBe(IPC_CONTRACT_COPY.recovery)
  })

  it('rejects an invalid merge source without replacing the current status', async () => {
    const store = ready()
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: { ...clean, mergeState: { sourceRef: 42 } } })
    expect(await store.refreshRepository()).toBe(false)
    expect(store.refreshError?.code).toBe('validation')
    expect(store.status).toEqual(dirty)
  })

  it('submits automatic graph and bulk worktree reads in the background lane', async () => {
    const store = ready()
    expect(await store.refreshRepository()).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledWith(repoPath, { seedFilter: null, pinnedSha: null, lane: READ_LANE.background })
    expect(commands.getWorktreeStates).toHaveBeenCalledWith(repoPath, [linked.path], READ_LANE.background)
    await store.loadWorktrees()
    expect(commands.getWorktreeStates).toHaveBeenLastCalledWith(repoPath, [current.path, linked.path], READ_LANE.interactive)
    await store.selectCommit(childCommit.sha)
    expect(commands.listDiffFiles).toHaveBeenCalled()
  })

  it('skips a graph read when the token matches while reconciling working-tree status', async () => {
    const store = ready()
    store.branches = [makeBranch('main', childCommit.sha)]
    store.commitGraph = [childCommit, rootCommit]
    const graph = store.commitGraph
    const layout = store.commitGraphLayout

    expect(await store.refreshRepository(null, true)).toBe(true)
    expect(commands.getCommitGraph).not.toHaveBeenCalled()
    expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
    expect(store.status).toEqual(clean)
    expect(store.commitGraph).toBe(graph)
    expect(store.commitGraphLayout).toBe(layout)
    expect(store.refreshRevision).toBe(1)
    expect(store.graphRefreshRevision).toBe(0)
  })

  it('advances the view revision when content changes without graph or status metadata changes', async () => {
    const store = ready()
    store.branches = [makeBranch('main', childCommit.sha)]
    store.commitGraph = [childCommit, rootCommit]
    store.status = clean
    const graph = store.commitGraph
    const status = store.status

    expect(await store.refreshRepository(null, true)).toBe(true)
    expect(commands.getCommitGraph).not.toHaveBeenCalled()
    expect(store.commitGraph).toBe(graph)
    expect(store.status).toBe(status)
    expect(store.refreshRevision).toBe(1)
  })

  it('keeps an expanded graph cursor through an unchanged-token reconciliation', async () => {
    const store = ready()
    store.branches = [makeBranch('main', childCommit.sha)]
    const snapshotId = 'history-snapshot'
    const position = 'next-page'
    const olderCommit = { ...rootCommit, sha: 'f'.repeat(40) }
    const first = graphData([childCommit, rootCommit])
    const second = graphData([olderCommit])
    commands.getCommitGraphPage.mockResolvedValueOnce({ status: 'ok', data: {
      snapshotId, nodes: first.nodes, layout: first.layout, refs: [], openingRails: [],
      nextCursor: { snapshotId, position }, hasMore: true, truncation: null,
    } }).mockResolvedValueOnce({ status: 'ok', data: {
      snapshotId, nodes: second.nodes, layout: second.layout, refs: [], openingRails: [],
      nextCursor: null, hasMore: false, truncation: null,
    } })
    commands.getCommitGraphRefsPage.mockResolvedValue({ status: 'ok', data: { snapshotId, refs: [], totalRefs: 0, nextOffset: null } })
    const scope = effectScope()
    try {
      const pages = scope.run(useGraphPages)!
      expect(await pages.loadMore()).toBe(true)
      const expandedGraph = store.commitGraph
      expect(await store.refreshRepository(null, true)).toBe(true)
      expect(commands.getCommitGraph).not.toHaveBeenCalled()
      expect(store.refreshRevision).toBe(1)
      expect(store.graphRefreshRevision).toBe(0)
      expect(store.commitGraph).toBe(expandedGraph)
      expect(pages.initialized.value).toBe(true)
      expect(await pages.loadMore()).toBe(true)
      expect(commands.getCommitGraphPage.mock.calls[1]?.[1].cursor).toEqual({ snapshotId, position })
      expect(store.commitGraph.map(commit => commit.sha)).toEqual([childCommit.sha, rootCommit.sha, olderCommit.sha])
    } finally {
      scope.stop()
    }
  })

  it('reads the graph when branches changed despite a matching token', async () => {
    const store = ready()
    expect(await store.refreshRepository(null, true)).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledOnce()
    expect(store.commitGraph).toEqual([childCommit, rootCommit])
  })

  it('clears branch and graph load failures when refresh restores both sections', async () => {
    const store = ready()
    store.$patch({
      branchLoadError: { code: 'git', message: 'Branch scan failed' },
      graphLoadError: { code: 'git', message: 'Graph scan failed' },
    })
    expect(await store.refreshRepository()).toBe(true)
    expect(store.branchLoadError).toBeNull()
    expect(store.graphLoadError).toBeNull()
    expect(store.branches).toEqual([makeBranch('main', childCommit.sha)])
    expect(store.commitGraph).toEqual([childCommit, rootCommit])
  })

  it('passes the refreshed branch target for a non-first pin', async () => {
    const store = ready()
    const branch = makeBranch('main', rootCommit.sha)
    seedGraphPin(repoPath, branch.fullName)
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [branch] })
    expect(await store.refreshRepository()).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledWith(repoPath, { seedFilter: null, pinnedSha: rootCommit.sha, lane: READ_LANE.background })
  })

  it('coalesces refreshes, retains the view during reads, and adopts externally committed clean state', async () => {
    const store = ready()
    const deferredGraph = deferred<unknown>()
    commands.getCommitGraph.mockReturnValue(deferredGraph.promise)
    const oldGraph = store.commitGraph
    const oldStatus = store.status
    const oldDiff = store.commitDiffFiles
    const first = store.refreshRepository()
    const second = store.refreshRepository()
    expect(store.refreshState).toBe('loading')
    expect(store.loadState).toBe('ready')
    expect(store.commitGraph).toBe(oldGraph)
    expect(store.commitDiffFiles).toBe(oldDiff)
    await vi.waitFor(() => expect(commands.getCommitGraph).toHaveBeenCalledTimes(1))
    deferredGraph.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    expect(await first).toBe(true)
    expect(await second).toBe(true)
    expect(store.commitGraph).toHaveLength(2)
    expect(store.commitGraph[0]!.sha).toBe(childCommit.sha)
    expect(oldStatus!.entries.length).toBeGreaterThan(0)
    expect(store.status).toEqual(clean)
    expect(store.worktreeRows).toHaveLength(2)
    expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
    expect(commands.getWorktreeStates).toHaveBeenCalledWith(repoPath, [linked.path], READ_LANE.background)
    expect(store.worktreeRows.every(row => row.state?.status.entries.length === 0)).toBe(true)
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(store.selectedPath).toBe('after.ts')
    expect(store.commitDiffFiles).toBe(oldDiff)
    expect(store.refreshState).toBe('ready')
    expect(store.refreshRevision).toBe(1)
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
  })

  it('retains unchanged graph and metadata identities without examining immutable diff content', async () => {
    const store = ready()
    await store.refreshRepository()
    const graph = store.commitGraph
    const branches = store.branches
    const status = store.status
    const rows = store.worktreeRows
    const diff = store.commitDiffFiles
    Object.defineProperty(diffFile, 'toJSON', { configurable: true, value: () => { throw new Error('Do not serialize immutable diff payloads') } })
    try {
      expect(await store.refreshRepository()).toBe(true)
      expect(store.commitGraph).toBe(graph)
      expect(store.branches).toBe(branches)
      expect(store.status).toBe(status)
      expect(store.worktreeRows).toBe(rows)
      expect(store.commitDiffFiles).toBe(diff)
      expect(store.refreshRevision).toBe(2)
      expect(store.graphRefreshRevision).toBe(2)
    } finally {
      Reflect.deleteProperty(diffFile, 'toJSON')
    }
  })

  it('keeps the last visible snapshot when the status read is invalid', async () => {
    const store = ready()
    const oldGraph = store.commitGraph
    const oldStatus = store.status
    const oldBranches = store.branches
    commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { ...clean, entries: [null] } })
    expect(await store.refreshRepository()).toBe(false)
    expect(store.refreshState).toBe('error')
    expect(store.refreshError?.code).toBe('validation')
    expect(store.refreshError?.message).toBe(SHELL_COPY.invalidDto)
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.commitGraph).toBe(oldGraph)
    expect(store.status).toBe(oldStatus)
    expect(store.branches).toBe(oldBranches)
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(store.refreshRevision).toBe(0)
  })

  it.each([
    { failure: 'error', code: 'git' },
    { failure: 'rejection', code: 'ipc' },
  ] as const)('keeps the old snapshot and revision on graph %s', async ({ failure, code }) => {
    const store = ready()
    const oldGraph = store.commitGraph
    const oldStatus = store.status
    const oldBranches = store.branches
    const oldRows = store.worktreeRows
    if (failure === 'error') commands.getCommitGraph.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Repository unavailable' } })
    else commands.getCommitGraph.mockRejectedValue(new Error('Disconnected'))
    expect(await store.refreshRepository()).toBe(false)
    expect(store.refreshState).toBe('error')
    expect(store.refreshError?.code).toBe(code)
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.commitGraph).toBe(oldGraph)
    expect(store.status).toBe(oldStatus)
    expect(store.branches).toBe(oldBranches)
    expect(store.worktreeRows).toBe(oldRows)
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(store.refreshRevision).toBe(0)
  })

  it.each(['error', 'superseded'] as const)('reads the graph on the next status-only refresh after the graph read was %s', async (interruption) => {
    const store = ready()
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', rootCommit.sha)] })
    const oldGraph = store.commitGraph
    const oldBranches = store.branches
    const interrupted = deferred<unknown>()
    commands.getCommitGraph.mockReturnValueOnce(interrupted.promise)
    const first = store.refreshRepository()
    await vi.waitFor(() => expect(commands.getCommitGraph).toHaveBeenCalledTimes(1))
    if (interruption === 'error') interrupted.resolve({ status: 'error', error: { code: 'git', message: 'Repository unavailable' } })
    else {
      store.cancelRepositoryRefresh()
      interrupted.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    }
    expect(await first).toBe(false)
    expect(store.commitGraph).toBe(oldGraph)
    expect(store.branches).toBe(oldBranches)

    expect(await store.refreshRepository(null, true)).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(2)
    expect(store.commitGraph.map(commit => commit.sha)).toEqual([childCommit.sha, rootCommit.sha])

    expect(await store.refreshRepository(null, true)).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(2)
  })

  it('publishes status, branches, worktrees and graph together after the graph read settles', async () => {
    const store = ready()
    const deferredGraph = deferred<unknown>()
    commands.getCommitGraph.mockReturnValue(deferredGraph.promise)
    const oldGraph = store.commitGraph
    const oldStatus = store.status
    const oldBranches = store.branches
    const oldRows = store.worktreeRows
    const refresh = store.refreshRepository()
    await vi.waitFor(() => expect(commands.getCommitGraph).toHaveBeenCalledTimes(1))
    expect(store.status).toBe(oldStatus)
    expect(store.branches).toBe(oldBranches)
    expect(store.worktreeRows).toBe(oldRows)
    expect(store.commitGraph).toBe(oldGraph)
    expect(store.refreshState).toBe('loading')
    expect(store.refreshRevision).toBe(0)
    deferredGraph.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    expect(await refresh).toBe(true)
    expect(store.status).toEqual(clean)
    expect(store.branches).toEqual([makeBranch('main', childCommit.sha)])
    expect(store.worktreeRows.map(row => row.worktree.path)).toEqual([current.path, linked.path])
    expect(store.refreshState).toBe('ready')
  })

  it('reads the graph in the requested lane before reporting status application', async () => {
    const store = ready()
    const deferredGraph = deferred<unknown>()
    commands.getCommitGraph.mockReturnValue(deferredGraph.promise)
    const onStatusApplied = vi.fn(() => { expect(store.status).toEqual(clean); expect(store.commitGraph).toHaveLength(2) })
    const refresh = store.refreshRepository(null, false, { lane: READ_LANE.interactive, onStatusApplied })
    await vi.waitFor(() => expect(commands.getCommitGraph).toHaveBeenCalledTimes(1))
    expect(onStatusApplied).not.toHaveBeenCalled()
    expect(commands.getCommitGraph).toHaveBeenCalledWith(repoPath, { seedFilter: null, pinnedSha: null, lane: READ_LANE.interactive })
    deferredGraph.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    expect(await refresh).toBe(true)
    expect(onStatusApplied).toHaveBeenCalledOnce()
  })

  it('recaptures the entire refresh after a graph identity race', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const identity: IpcError = { code: 'repository_identity_changed', message: 'Repository changed.' }
    commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
      .mockResolvedValueOnce({ status: 'ok', data: [makeBranch('main', rootCommit.sha)] })
    const submitted = new Set<number>()
    commands.getRepositoryStatus.mockImplementation(async (_path: string, job: JobId | null) => {
      if (job === null || submitted.has(job.sequence)) return { status: 'error', error: {
        code: 'ipc', message: 'job identity has already been submitted',
      } }
      submitted.add(job.sequence)
      return { status: 'ok', data: submitted.size === 1 ? clean : dirty }
    })
    commands.getCommitGraph.mockResolvedValueOnce({ status: 'error', error: identity })
      .mockResolvedValueOnce({ status: 'ok', data: graphData([childCommit, rootCommit]) })

    const refresh = store.refreshRepository()
    await vi.advanceTimersByTimeAsync(0)
    expect(commands.getCommitGraph).toHaveBeenCalledOnce()
    expect(store.status).toEqual(dirty)
    expect(store.branches).toEqual([makeBranch('main', rootCommit.sha)])
    expect(store.commitGraph).toEqual([rootCommit])
    expect(store.worktreeRows.map(row => row.worktree.path)).toEqual([linked.path])
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)

    expect(await refresh).toBe(true)
    expect(commands.listBranches).toHaveBeenCalledTimes(2)
    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(2)
    expect(submitted.size).toBe(2)
    expect(store.branches).toEqual([makeBranch('main', rootCommit.sha)])
    expect(store.status).toEqual(dirty)
    expect(store.commitGraph).toEqual([childCommit, rootCommit])
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('recaptures branches and status when the change token advances during a successful graph read', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = ready()
    const oldToken = rootCommit.sha
    const newToken = childCommit.sha
    let token = oldToken
    commands.getRepositoryChangeToken.mockImplementation(async () => ({ status: 'ok', data: token }))
    commands.getCommitGraph.mockImplementation(async () => {
      token = newToken
      return { status: 'ok', data: graphData([childCommit, rootCommit]) }
    })
    commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: [makeBranch('main', rootCommit.sha)] })
      .mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: dirty })
      .mockResolvedValue({ status: 'ok', data: clean })

    const refresh = store.refreshRepository()
    await vi.advanceTimersByTimeAsync(0)
    expect(commands.getCommitGraph).toHaveBeenCalledOnce()
    expect(store.commitGraph).toEqual([rootCommit])
    expect(store.branches).toEqual([makeBranch('main', rootCommit.sha)])
    expect(store.status).toEqual(dirty)
    expect(store.refreshRevision).toBe(0)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)

    expect(await refresh).toBe(true)
    expect(commands.getRepositoryChangeToken).toHaveBeenCalledTimes(4)
    expect(commands.listBranches).toHaveBeenCalledTimes(2)
    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(2)
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(2)
    expect(store.branches).toEqual([makeBranch('main', childCommit.sha)])
    expect(store.status).toEqual(clean)
    expect(store.commitGraph).toEqual([childCommit, rootCommit])
    expect(store.refreshRevision).toBe(1)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps the old snapshot when a command cancels a pending graph read', async () => {
    const store = ready()
    const graph = deferred<unknown>()
    commands.getCommitGraph.mockReturnValueOnce(graph.promise)
    store.stagingPending[REPOSITORY_COMMAND_LOCK] = true
    const oldBranches = store.branches
    const oldStatus = store.status
    const oldRows = store.worktreeRows
    const oldGraph = store.commitGraph
    const statusGeneration = store.statusGeneration
    const worktreeGeneration = store.worktreeGeneration
    const onStatusApplied = vi.fn(() => { delete store.stagingPending[REPOSITORY_COMMAND_LOCK] })
    const refresh = store.refreshRepository(null, false, { holdsCommandLock: true, onStatusApplied })
    await vi.waitFor(() => expect(commands.getCommitGraph).toHaveBeenCalledOnce())
    expect(onStatusApplied).not.toHaveBeenCalled()
    expect(store.stagingPending[REPOSITORY_COMMAND_LOCK]).toBe(true)
    store.cancelRepositoryRefresh()
    graph.resolve({ status: 'error', error: { code: 'repository_scope_busy', message: 'Repository metadata is changing.' } })
    expect(await refresh).toBe(false)
    expect(store.branches).toBe(oldBranches)
    expect(store.status).toBe(oldStatus)
    expect(store.worktreeRows).toBe(oldRows)
    expect(store.commitGraph).toBe(oldGraph)
    expect(store.statusGeneration).toBe(statusGeneration)
    expect(store.worktreeGeneration).toBe(worktreeGeneration)
    expect(store.refreshRevision).toBe(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('refreshes while the owning command holds the repository lock and refuses a foreign holder', async () => {
    const store = ready()
    store.stagingPending[REPOSITORY_COMMAND_LOCK] = true
    expect(await store.refreshRepository()).toBe(false)
    expect(commands.getRepositoryStatus).not.toHaveBeenCalled()
    const onStatusApplied = vi.fn(() => { delete store.stagingPending[REPOSITORY_COMMAND_LOCK] })
    expect(await store.refreshRepository(null, false, { holdsCommandLock: true, onStatusApplied })).toBe(true)
    expect(onStatusApplied).toHaveBeenCalledOnce()
    expect(store.status).toEqual(clean)
    expect(store.commitGraph).toHaveLength(2)
  })

  it('preserves a selected older commit and its diff when refresh replaces the initial window', async () => {
    const store = ready()
    commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
    const generation = store.commitDiffGeneration
    const files = store.commitDiffFiles
    expect(files.length).toBeGreaterThan(0)
    expect(await store.refreshRepository()).toBe(true)
    expect(store.commitGraph).toEqual([childCommit])
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(store.selectedCommit).toEqual(rootCommit)
    expect(store.commitDiffFiles).toBe(files)
    expect(store.commitDiffGeneration).toBe(generation)
    expect(store.commitDiffError).toBeNull()
    await store.selectCommit(rootCommit.sha)
    expect(commands.listDiffFiles).toHaveBeenCalledWith(repoPath, {
      kind: 'emptyTreeToTree', newSha: rootCommit.sha,
    }, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(store.commitDiffLoadState).toBe('ready')
  })

  it('preserves a pending indexed selection while its metadata is being located', async () => {
    const store = ready()
    const pendingSha = 'f'.repeat(40)
    store.resetCommitDiff()
    store.selectedSha = pendingSha
    expect(await store.refreshRepository()).toBe(true)
    expect(store.selectedSha).toBe(pendingSha)
    expect(store.commitDiffLoadState).toBe('idle')
    expect(store.commitDiffError).toBeNull()
  })

  it('preserves the latest selection made while a refresh is in flight', async () => {
    const store = ready()
    store.commitGraph = [childCommit, rootCommit]
    const graph = deferred<unknown>()
    commands.getCommitGraph.mockReturnValue(graph.promise)
    const refresh = store.refreshRepository()
    await store.selectCommit(childCommit.sha)
    await store.selectPath('after.ts')
    const diff = store.commitDiffFiles
    expect(diff).toHaveLength(1)
    expect(store.selectedDiffFile).toBe(diff[0])
    expect(store.commitDiffLoadState).toBe('ready')
    graph.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    expect(await refresh).toBe(true)
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.selectedPath).toBe('after.ts')
    expect(store.commitDiffFiles).toBe(diff)
  })

  it('keeps a removal confirmation opened during a background refresh', async () => {
    const store = ready()
    const graph = deferred<unknown>()
    commands.getCommitGraph.mockReturnValueOnce(graph.promise)
    const refresh = store.refreshRepository()
    await vi.waitFor(() => expect(commands.getCommitGraph).toHaveBeenCalledOnce())
    store.requestWorktreeRemoval(linked.path)
    expect(store.worktreeConfirmation?.paths).toEqual([linked.path])
    graph.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    expect(await refresh).toBe(true)
    expect(store.worktreeConfirmation?.paths).toEqual([linked.path])
    expect(store.worktreeConfirmation?.generation).toBe(store.worktreeGeneration)
  })

  it.each(['navigation', 'repository', 'status', 'worktrees'] as const)('rejects a refresh superseded by %s', async (change) => {
    const store = ready()
    const graph = deferred<unknown>()
    commands.getCommitGraph.mockReturnValueOnce(graph.promise)
    const refresh = store.refreshRepository()
    await vi.waitFor(() => expect(commands.getCommitGraph).toHaveBeenCalledTimes(1))
    if (change === 'navigation') store.cancelRepositoryRefresh()
    if (change === 'repository') await store.loadRepository('/other')
    if (change === 'status') await store.refreshStagingStatus()
    if (change === 'worktrees') await store.loadWorktrees()
    const expectedGraph = store.commitGraph
    const expectedStatus = store.status
    graph.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    expect(await refresh).toBe(false)
    expect(store.commitGraph).toBe(expectedGraph)
    expect(store.status).toBe(expectedStatus)
    expect(store.refreshState).not.toBe('loading')
    expect(store.refreshRevision).toBe(0)
  })

  it('lets a user mutation invalidate background reads and skips refresh during its pending operation', async () => {
    const store = ready()
    const graph = deferred<unknown>()
    const mutation = deferred<Result<null, IpcError>>()
    commands.getCommitGraph.mockReturnValue(graph.promise)
    commands.stageFile.mockReturnValue(mutation.promise)
    const refresh = store.refreshRepository()
    const stage = store.mutateFile('source.ts', 'stage')
    expect(commands.stageFile).toHaveBeenCalledTimes(1)
    expect(await store.refreshRepository()).toBe(false)
    graph.resolve({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    expect(await refresh).toBe(false)
    mutation.resolve({ status: 'error', error: { code: 'staging', message: 'User mutation result' } })
    await stage
    expect(store.stagingError?.message).toBe('User mutation result')
    expect(store.commitGraph).toEqual([rootCommit])
    expect(store.refreshRevision).toBe(0)
  })

  it.each(['missing', 'invalidRepository', 'permissionDenied'] as const)('records %s worktree unavailability from its typed reason', async (reason) => {
    const store = ready()
    commands.getWorktreeStates.mockResolvedValue({ status: 'ok', data: [{ path: linked.path, state: null, error: 'untrusted diagnostic', unavailableReason: reason }] })
    expect(await store.refreshRepository()).toBe(true)
    expect(store.worktreeRows).toHaveLength(2)
    const failedRows = store.worktreeRows.filter(row => row.worktree.path !== repoPath)
    expect(failedRows.length).toBeGreaterThan(0)
    expect(failedRows.every(row => row.state === null && row.error === null
      && row.worktree.unavailableReason === reason)).toBe(true)
    expect(store.worktreeRows.find(row => row.worktree.path === repoPath)?.state?.status).toEqual(clean)
  })

  it('preserves a working comparison during background loading but prevents hunk mutation', async () => {
    const store = ready()
    store.diffFiles = markRaw([diffFile])
    store.diffLoadState = 'ready'
    const previous = store.diffFiles
    const response = deferred<unknown>()
    commands.listDiffFiles.mockReturnValue(response.promise)
    const pending = store.loadDiff(true)
    expect(store.diffFiles).toBe(previous)
    expect(store.diffLoadState).toBe('loading')
    await store.mutateHunk('opaque-selection', 'stage')
    expect(store.stagingError?.code).toBe('validation')
    response.resolve({ status: 'ok', data: [] })
    await pending
    expect(store.diffFiles).toHaveLength(0)
    expect(store.diffLoadState).toBe('ready')
  })

  it.each([
    { kind: 'commit', failure: 'result' },
    { kind: 'commit', failure: 'rejection' },
    { kind: 'working', failure: 'result' },
    { kind: 'working', failure: 'rejection' },
  ] as const)('keeps a busy $kind diff $failure loading without a Message until it lists', async ({ kind, failure }) => {
    vi.useFakeTimers()
    try {
      const store = ready()
      const busy: IpcError = { code: 'repository_scope_busy', message: 'Repository metadata is changing.' }
      const busyResponses = TRANSIENT_READ_RETRY.attempts * 4
      commands.listDiffFiles.mockImplementation(async () => {
        if (commands.listDiffFiles.mock.calls.length > busyResponses) return { status: 'ok', data: [diffFile] }
        if (failure === 'rejection') throw busy
        return { status: 'error', error: busy }
      })
      const read = kind === 'commit' ? store.loadCommitDiff() : store.loadDiff()
      for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
        await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
        expect(commands.listDiffFiles).toHaveBeenCalledTimes(attempt + 1)
        if (attempt < busyResponses) {
          expect(kind === 'commit' ? store.commitDiffLoadState : store.diffLoadState).toBe('loading')
        }
        expect(useBackgroundTasksStore().failures).toHaveLength(0)
        expect(useMessagesStore().items).toHaveLength(0)
      }
      await read
      expect(commands.listDiffFiles).toHaveBeenCalledTimes(busyResponses + 1)
      expect(kind === 'commit' ? store.commitDiffLoadState : store.diffLoadState).toBe('ready')
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it.each(['commit', 'working'] as const)('retries an exhausted %s file hydration without a Message', async kind => {
    vi.useFakeTimers()
    try {
      const store = ready()
      const busy: IpcError = { code: 'repository_scope_busy', message: 'Repository metadata is changing.' }
      commands.getDiffFile.mockResolvedValue({ status: 'error', error: busy })
      const read = kind === 'commit' ? store.loadCommitDiff() : store.loadDiff()
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * (1 + TRANSIENT_READ_RETRY.multiplier))
      await read
      expect(commands.getDiffFile).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
      const initialJobs = commands.getDiffFile.mock.calls.map(call => call[3] as JobId)
      expect(new Set(initialJobs.map(job => job.sequence)).size).toBe(initialJobs.length)
      expect(kind === 'commit' ? store.commitDiffLoadState : store.diffLoadState).toBe('idle')
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)

      commands.getDiffFile.mockResolvedValue({ status: 'ok', data: diffFile })
      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      await flushPromises()
      expect(commands.getDiffFile).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
      expect(kind === 'commit' ? store.commitDiffLoadState : store.diffLoadState).toBe('ready')
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })
})

describe('repository refresh background task', () => {
  it('registers a refresh task while the reload runs and settles it on success', async () => {
    const store = ready()
    const tasks = useBackgroundTasksStore()
    const status = deferred<Result<RepositoryStatus, IpcError>>()
    commands.getRepositoryStatus.mockReturnValueOnce(status.promise)
    const refresh = store.refreshRepository()
    await vi.waitFor(() => expect(tasks.tasks.map(task => [task.kind, task.repoPath])).toEqual([['refresh', repoPath]]))
    status.resolve({ status: 'ok', data: clean })
    expect(await refresh).toBe(true)
    await Promise.resolve()
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('reports a failed refresh with a retry that reruns it and clears the failure', async () => {
    const store = ready()
    const tasks = useBackgroundTasksStore()
    const failure: IpcError = { code: 'git', message: 'index locked' }
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'error', error: failure })
    expect(await store.refreshRepository()).toBe(false)
    await Promise.resolve()
    expect(store.refreshError).toEqual(failure)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ kind: 'refresh', repoPath, message: failure.message })
    tasks.retry(tasks.failures[0]!.id)
    expect(tasks.tasks).toHaveLength(1)
    await vi.waitFor(() => { expect(tasks.tasks).toHaveLength(0) })
    expect(store.refreshState).toBe('ready')
    expect(tasks.failures).toHaveLength(0)
  })

  it('abandons a cancelled refresh without recording a failure', async () => {
    const store = ready()
    const tasks = useBackgroundTasksStore()
    const status = deferred<Result<RepositoryStatus, IpcError>>()
    commands.getRepositoryStatus.mockReturnValueOnce(status.promise)
    const refresh = store.refreshRepository()
    await vi.waitFor(() => expect(tasks.tasks).toHaveLength(1))
    store.cancelRepositoryRefresh()
    expect(tasks.tasks).toHaveLength(0)
    expect(store.refreshState).toBe('idle')
    status.resolve({ status: 'ok', data: clean })
    expect(await refresh).toBe(false)
    await Promise.resolve()
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })
})

describe('diff reload background task', () => {
  it('registers a Refreshing diff task with the file path while hunk mutation stays blocked, then settles it', async () => {
    const store = ready()
    const tasks = useBackgroundTasksStore()
    store.diffFiles = markRaw([diffFile])
    store.workingDiffPath = 'after.ts'
    store.diffLoadState = 'ready'
    const previous = store.diffFiles
    const response = deferred<unknown>()
    commands.listDiffFiles.mockReturnValue(response.promise)
    const pending = store.loadDiff(true)
    await vi.waitFor(() => { expect(tasks.tasks).toHaveLength(1) })
    expect(tasks.tasks[0]).toMatchObject({ kind: 'diff', repoPath, detail: 'after.ts' })
    const diffTaskId = tasks.tasks[0]!.id
    expect(store.diffFiles).toBe(previous)
    await store.mutateHunk('opaque-selection', 'stage')
    expect(store.stagingError?.code).toBe('validation')
    response.resolve({ status: 'ok', data: [diffFile] })
    await pending
    expect(store.diffLoadState).toBe('ready')
    expect(tasks.tasks.filter(task => task.id === diffTaskId || task.kind === 'diff')).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.kind === 'diff')).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.kind === 'component-progress' && failure.message === store.stagingError?.message)).toHaveLength(1)
  })

  it('reports a failed diff reload in the background tasks with a retry', async () => {
    const store = ready()
    const tasks = useBackgroundTasksStore()
    store.diffFiles = markRaw([diffFile])
    store.workingDiffPath = 'after.ts'
    store.diffLoadState = 'ready'
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: { code: 'diff', message: 'diff unavailable' } })
    await store.loadDiff(true)
    expect(store.diffLoadState).toBe('error')
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures.map(failure => [failure.kind, failure.detail, failure.message])).toEqual([['diff', 'after.ts', 'diff unavailable']])
    tasks.retry(tasks.failures[0]!.id)
    await vi.waitFor(() => { expect(commands.listDiffFiles).toHaveBeenCalledTimes(2) })
    await vi.waitFor(() => { expect(tasks.tasks).toHaveLength(0) })
    expect(tasks.failures).toHaveLength(0)
  })

  it('registers no task for a first diff load and records the scope the lists were loaded for', async () => {
    const store = ready()
    const tasks = useBackgroundTasksStore()
    expect(store.diffLoadedFor).toBeNull()
    const loading = store.loadDiff()
    expect(store.diffLoadedFor).toBeNull()
    await loading
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffLoadedFor).toEqual(workingListScope(repoPath, { kind: 'workdirToIndex' }))
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    store.resetDiff()
    expect(store.diffLoadedFor).toBeNull()
  })
})

describe('loaded scope for every diff target', () => {
  const sha = childCommit.sha
  const parent = rootCommit.sha
  it.each([
    { name: 'treeToWorkdir', target: { kind: 'treeToWorkdir', sha } },
    { name: 'treeToTree', target: { kind: 'treeToTree', oldSha: parent, newSha: sha } },
  ] as const)('records the $name target the lists were loaded for', async ({ target }) => {
    const store = ready()
    store.setDiffTarget(target)
    expect(store.diffLoadedFor).toBeNull()
    await store.loadDiff()
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffLoadedFor).toEqual(workingListScope(repoPath, target))
    expect(store.diffLoadedFor).not.toEqual(workingListScope(repoPath, { kind: 'workdirToIndex' }))
  })
})
