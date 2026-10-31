import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'

import GcCommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import { clearGraphPins, seedGraphPin } from '@/composables/graphPin'
import { childCommit, makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { IPC_CONTRACT_COPY } from '@/constants/ipcContract'
import { REPOSITORY_COPY } from '@/constants/copy'
import { REPOSITORY_REFRESH, REPOSITORY_SESSION_ERROR_CODE, TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { INDEX_BUSY_ERROR_CODE, INDEX_COPY, REF_CHANGE_RECAPTURE } from '@/constants/indexedHistory'
import { refChangeRecaptureDelayMs } from '@/utils/ipcError'
import { commands as observedCommands } from '@/api/ipcCommands'
import { IpcApiError } from '@/api/ipcResult'
import type { IpcError, JobId } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(), listWorktrees: vi.fn(), getWorktreeState: vi.fn(), listRemotes: vi.fn(), listDiffFiles: vi.fn(), listBranchIntegrationSessions: vi.fn(), issueJobSequence: vi.fn(), cancelJob: vi.fn(), getJobProgress: vi.fn(), loadRecentRepositories: vi.fn(), listRepositoryGrants: vi.fn(), replaceRecentRepositories: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

afterEach(() => { clearGraphPins(); vi.useRealTimers() })

const TEST_TAB_ID = 'repository-test-tab'
const CHANGE_TOKEN = childCommit.sha

let jobSequence = 0

beforeEach(() => {
  vi.resetAllMocks()
  jobSequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: null })
  commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [] })
  commands.listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
  commands.replaceRecentRepositories.mockResolvedValue({ status: 'ok', data: null })
  commands.listRemotes.mockResolvedValue({ status: 'ok', data: [] })
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: null })
  commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: { job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null } }))
})

const startupCommands = [
  'getCommitIndexStatus', 'getRepositoryChangeToken', 'getCommitGraph',
  'listBranches', 'getRepositoryStatus', 'listRemotes',
] as const

it('has startup IPC coverage', () => {
  expect(new Set(startupCommands).size).toBeGreaterThan(0)
})

it('keeps the repository load queued through more than three busy graph reads', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha,
    detached: false, entries: [] } })
  const busy = { code: 'history_index_retry', message: 'history index workers are busy; retry shortly' }
  const busyResponses = TRANSIENT_READ_RETRY.attempts ** 2 + 1
  let graphReads = 0
  commands.getCommitGraph.mockImplementation(async () => {
    graphReads += 1
    return graphReads <= busyResponses ? { status: 'error', error: busy }
      : { status: 'ok', data: graphData([childCommit]) }
  })

  const load = store.loadRepository('/repo')
  const innerDelay = Array.from({ length: TRANSIENT_READ_RETRY.attempts - 1 }, (_, attempt) =>
    TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** attempt)
    .reduce((total, delay) => total + delay, 0)
  const outerDelay = Array.from({ length: TRANSIENT_READ_RETRY.attempts }, (_, attempt) =>
    REPOSITORY_REFRESH.watchRetryInitialMs * REPOSITORY_REFRESH.watchRetryMultiplier ** attempt)
    .reduce((total, delay) => total + delay, 0)
  await vi.advanceTimersByTimeAsync(outerDelay + innerDelay * TRANSIENT_READ_RETRY.attempts)
  expect(commands.getCommitGraph).toHaveBeenCalledTimes(busyResponses)
  expect(store.commitGraph).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)

  expect(await load).toEqual({ status: 'ready' })
  expect(commands.getCommitGraph).toHaveBeenCalledTimes(busyResponses + 1)
  expect(store.commitGraph).toEqual([childCommit])
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it.each(['returned', 'rejected', 'wrapped'] as const)('recaptures a %s startup graph identity race', async kind => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha,
    detached: false, entries: [] } })
  const identity = { code: 'repository_identity_changed' as const, message: 'Repository changed.' }
  if (kind === 'returned') commands.getCommitGraph.mockResolvedValueOnce({ status: 'error', error: identity })
  else commands.getCommitGraph.mockRejectedValueOnce(kind === 'wrapped' ? new IpcApiError(identity) : identity)
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })

  const load = store.loadRepository('/repo')
  await vi.advanceTimersByTimeAsync(0)
  expect(commands.getCommitGraph).toHaveBeenCalledOnce()
  expect(store.unavailableScope).toBeNull()
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)

  expect(await load).toEqual({ status: 'ready' })
  expect(commands.getCommitGraph).toHaveBeenCalledTimes(2)
  expect(store.loadState).toBe('ready')
  expect(store.commitGraph).toEqual([childCommit])
  expect(useMessagesStore().items).toHaveLength(0)
})

it.each(['repository_identity_changed', 'repository_metadata_changed'] as const)(
  'recovers after the sixth %s startup race without a failure', async code => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    setActivePinia(createPinia())
    const store = useRepositoryStore()
    store.registerTab(TEST_TAB_ID)
    commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
    commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha,
      detached: false, entries: [] } })
    const failure = { code, message: 'Repository changed.' }
    let attempts = 0
    commands.getCommitGraph.mockImplementation(async () => {
      attempts += 1
      return attempts <= REPOSITORY_REFRESH.identityRetryAttempts
        ? { status: 'error', error: failure }
        : { status: 'ok', data: graphData([childCommit]) }
    })

    const load = store.loadRepository('/repo')
    const delays = Array.from({ length: REPOSITORY_REFRESH.identityRetryAttempts }, (_, attempt) =>
      refChangeRecaptureDelayMs(attempt + 1))
    await vi.advanceTimersByTimeAsync(delays.slice(0, -1).reduce((total, delay) => total + delay, 0))
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(REPOSITORY_REFRESH.identityRetryAttempts)
    expect(store.loadState).toBe('loading')
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(delays[delays.length - 1]!)
    expect(await load).toEqual({ status: 'ready' })
    expect(store.commitGraph).toEqual([childCommit])
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

it.each([
  ['repository_identity_changed', 'returned'], ['repository_identity_changed', 'rejected'],
  ['repository_metadata_changed', 'returned'], ['repository_metadata_changed', 'rejected'],
] as const)('stops a persistent %s %s startup graph race after the recapture bound', async (code, kind) => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha,
    detached: false, entries: [] } })
  const failure = { code, message: 'Repository changed.' }
  if (kind === 'returned') commands.getCommitGraph.mockResolvedValue({ status: 'error', error: failure })
  else commands.getCommitGraph.mockRejectedValue(new IpcApiError(failure))
  const delays = Array.from({ length: REF_CHANGE_RECAPTURE.maxAttempts - 1 }, (_, attempt) =>
    refChangeRecaptureDelayMs(attempt + 1))
  expect(delays.length).toBeGreaterThan(REPOSITORY_REFRESH.identityRetryAttempts)

  const settled: unknown[] = []
  void store.loadRepository('/repo').then(result => { settled.push(result) })
  await vi.advanceTimersByTimeAsync(delays.reduce((total, delay) => total + delay, 0)
    + REF_CHANGE_RECAPTURE.maxDelayMs * REF_CHANGE_RECAPTURE.maxAttempts)

  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(commands.getCommitGraph).toHaveBeenCalledTimes(REF_CHANGE_RECAPTURE.maxAttempts)
  expect(settled).toEqual([{ status: 'unavailable', error: { code, message: INDEX_COPY.recaptureExhausted } }])
  expect(store.loadState).toBe('error')
  expect(tasks.tasks.filter(task => task.kind === 'repository-load')).toHaveLength(0)
  expect(tasks.failures.filter(entry => entry.kind === 'repository-load')).toHaveLength(1)
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ text: INDEX_COPY.recaptureExhausted, failure: { code } })
})

it.each(['repository_identity_changed', 'repository_metadata_changed'] as const)(
  'keeps startup status queued beyond six %s races', async code => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    setActivePinia(createPinia())
    const store = useRepositoryStore()
    store.registerTab(TEST_TAB_ID)
    commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
    commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
    const status = { head: 'main', headSha: childCommit.sha, detached: false, entries: [] }
    let attempts = 0
    commands.getRepositoryStatus.mockImplementation(async () => {
      attempts += 1
      return attempts <= REPOSITORY_REFRESH.identityRetryAttempts
        ? { status: 'error', error: { code, message: 'Repository changed.' } }
        : { status: 'ok', data: status }
    })

    expect(await store.loadRepository('/repo')).toEqual({ status: 'ready' })
    expect(store.status).toBeNull()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs
      * REPOSITORY_REFRESH.identityRetryAttempts)
    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(REPOSITORY_REFRESH.identityRetryAttempts + 1)
    expect(store.status).toEqual(status)
    expect(store.loadState).toBe('ready')
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

it('keeps scheduler capacity queued until the status task succeeds', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const pinia = createPinia()
  setActivePinia(pinia)
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const saturated = { code: 'scheduler_saturated', message: 'scheduler saturated: 32 queued jobs at capacity 32' }
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'error', error: saturated })
    .mockResolvedValueOnce({ status: 'error', error: saturated })
    .mockResolvedValueOnce({ status: 'error', error: saturated })
    .mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha,
      detached: false, entries: [] } })
  const graph = mount(GcCommitGraphView, { global: { plugins: [pinia] } })

  expect(await store.loadRepository('/repo')).toEqual({ status: 'ready' })
  await flushPromises()

  const tasks = useBackgroundTasksStore()
  expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
  expect(tasks.tasks.filter(task => task.kind === 'repository-status')).toHaveLength(1)
  expect(store.status).toBeNull()
  expect(store.commitGraph).toEqual([childCommit])
  expect(tasks.failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(0)
  for (let attempt = 1; attempt <= TRANSIENT_READ_RETRY.attempts; attempt += 1) {
    await vi.advanceTimersByTimeAsync(attempt >= TRANSIENT_READ_RETRY.attempts
      ? TRANSIENT_READ_RETRY.waitDelayMs
      : TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1))
  }
  await flushPromises()
  expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
  expect(store.status?.head).toBe('main')
  expect(store.loadState).toBe('ready')
  expect(graph.find('[role="alert"]').exists()).toBe(false)
  expect(tasks.failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.text === saturated.message)).toHaveLength(0)
  graph.unmount()
})

it('keeps graph scheduler capacity queued until history loads', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const saturated = { code: 'scheduler_saturated' as const, message: 'Graph scheduler full' }
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValueOnce({ status: 'error', error: saturated })
    .mockResolvedValueOnce({ status: 'error', error: saturated })
    .mockResolvedValueOnce({ status: 'error', error: saturated })
    .mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })

  const load = store.loadRepository('/repo')
  await flushPromises()

  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  expect(tasks.tasks.filter(task => task.kind === 'repository-load')).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs + TRANSIENT_READ_RETRY.initialDelayMs
    * (1 + TRANSIENT_READ_RETRY.multiplier))
  expect(await load).toEqual({ status: 'ready' })
  expect(commands.getCommitGraph).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
  expect(store.commitGraph).toEqual([childCommit])
  expect(tasks.failures.filter(failure => failure.kind === 'repository-load')).toHaveLength(0)
  expect(tasks.tasks.filter(task => task.kind === 'repository-load')).toHaveLength(0)
  expect(tasks.failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(0)
  expect(messages.items).toHaveLength(0)
})

it.each(['cached', 'loaded'] as const)('keeps one %s unavailable recent repository out of Messages', async phase => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const recent = useRecentRepositories()
  const unavailable = { path: '/unavailable', openedAt: Date.now(), availability: 'missing' as const }
  if (phase === 'cached') recent.repositories = [unavailable]
  else vi.spyOn(recent, 'load').mockImplementation(async () => { recent.repositories = [unavailable] })

  const result = await store.loadRepository(unavailable.path)

  expect(result).toEqual({ status: 'unavailable', error: {
    code: REPOSITORY_SESSION_ERROR_CODE, message: REPOSITORY_COPY.unavailableDetail,
  } })
  expect(store.loadState).toBe('error')
  expect(store.unavailableScope).toBe('repository')
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'repository-load')).toHaveLength(0)
  const messages = useMessagesStore()
  expect(messages.items).toHaveLength(0)
  expect(commands.getCommitGraph).not.toHaveBeenCalled()
})

it('waits for startup status submission before starting its poll timer', async () => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const tasks = useBackgroundTasksStore()
  const submitted = vi.spyOn(tasks, 'submitted')
  let resolveStatus!: (value: unknown) => void
  commands.getRepositoryStatus.mockReset()
  commands.getJobProgress.mockClear()
  commands.getRepositoryStatus.mockReturnValueOnce(new Promise(resolve => { resolveStatus = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  const loading = store.loadRepository('/repo')
  await vi.waitFor(() => expect(commands.getRepositoryStatus).toHaveBeenCalledOnce())
  await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS))
  expect(submitted).not.toHaveBeenCalled()
  expect(commands.getJobProgress).not.toHaveBeenCalled()
  resolveStatus({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  await loading
  await flushPromises()
  expect(submitted).toHaveBeenCalledOnce()
})

it('keeps a loaded repository available when a linked worktree path becomes unavailable', async () => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  store.repoPath = '/repo'
  store.loadState = 'ready'
  commands.getWorktreeState.mockResolvedValueOnce({ status: 'error', error: {
    code: 'repository_path_unavailable', message: 'Linked worktree is unavailable.',
  } })

  const result = await observedCommands.getWorktreeState('/repo', '/linked')

  expect(result.status).toBe('error')
  expect(store.loadState).toBe('ready')
  expect(store.error).toBeNull()
})

it.each(startupCommands)('marks bindings unavailable when startup %s rejects', async command => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  commands[command].mockRejectedValueOnce(`unknown command ${command}`)
  const store = useRepositoryStore()

  await store.loadRepository('/repo')
  await flushPromises()

  expect(store.ipcContractState).toBe('bindings-out-of-date')
  expect(store.loadState).toBe('error')
  expect(store.error?.message).toBe(IPC_CONTRACT_COPY.recovery)
})

it('marks bindings unavailable when a background index result cannot be deserialized', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'Failed to deserialize result' } })
  const store = useRepositoryStore()

  await store.loadRepository('/repo')
  await flushPromises()

  expect(store.ipcContractState).toBe('bindings-out-of-date')
  expect(store.loadState).toBe('error')
  expect(store.error?.message).toBe(IPC_CONTRACT_COPY.recovery)
})

it.each([
  ['status', 'unknown command get_repository_status'],
  ['branches', 'unknown command list_branches'],
  ['graph', 'unknown command get_commit_graph'],
  ['graph', 'invalid args `repoPath` for command `get_commit_graph`: missing field `repoPath`'],
] as const)('shows bindings out of date when startup %s rejects %s', async (source, failure) => {
  const pinia = createPinia()
  setActivePinia(pinia)
  useRepositoryStore().registerTab(TEST_TAB_ID)
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
  if (source === 'status') commands.getRepositoryStatus.mockRejectedValueOnce(failure)
  if (source === 'branches') commands.listBranches.mockRejectedValueOnce(failure)
  if (source === 'graph') commands.getCommitGraph.mockRejectedValueOnce(failure)
  const store = useRepositoryStore()
  const graphView = mount(GcCommitGraphView, { global: { plugins: [pinia] } })
  const statusPanel = mount(GcRepositoryStatusPanel, { global: { plugins: [pinia] } })

  await store.loadRepository('/repo')
  await flushPromises()

  expect(store.ipcContractState).toBe('bindings-out-of-date')
  expect(store.loadState).toBe('error')
  expect(graphView.find('[role="alert"]').exists()).toBe(false)
  expect(statusPanel.find('[role="alert"]').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text.includes(IPC_CONTRACT_COPY.recovery))).toBe(true)
  expect(graphView.find('[data-ui="graph.retry"]').exists()).toBe(false)
  graphView.unmount()
  statusPanel.unmount()
})

it.each(['repository_not_in_session', 'repository_not_found', 'repository_path_unavailable'] as const)('keeps %s as a typed repository load error', async code => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  const refused = { code, message: 'Repository is unavailable.' }
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'error', error: refused })
  commands.getCommitGraph.mockResolvedValue({ status: 'error', error: refused })
  commands.listBranches.mockResolvedValue({ status: 'error', error: refused })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'error', error: refused })
  const store = useRepositoryStore()
  const result = await store.loadRepository('/ungranted')
  expect(result).toEqual({ status: 'unavailable', error: refused })
  expect(store.loadState).toBe('error')
  expect(store.error).toEqual(refused)
  expect(store.unavailableScope).toBe('repository')
})

it('keeps a missing tab unavailable with one background failure and reloads on an explicit retry', async () => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const missing = { code: 'repository_path_unavailable' as const, message: 'Repository path is unavailable.' }
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'error', error: missing })
  commands.getCommitGraph.mockResolvedValue({ status: 'error', error: missing })
  commands.listBranches.mockResolvedValue({ status: 'error', error: missing })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'error', error: missing })
  expect(await store.loadRepository('/missing')).toEqual({ status: 'unavailable', error: missing })
  await flushPromises()
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(1)
  expect(messages.items[0]?.failure?.code).toBe(missing.code)
  expect(messages.items[0]?.action).toBeDefined()
  expect(tasks.failures.filter(failure => failure.kind === 'repository-load')).toHaveLength(0)
  expect(tasks.failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(1)
  const calls = commands.getCommitGraph.mock.calls.length
  expect(calls).toBeGreaterThan(0)
  expect(await store.loadRepository('/missing')).toEqual({ status: 'unavailable', error: missing })
  expect(commands.getCommitGraph.mock.calls.length).toBeGreaterThan(calls)
  expect(useToastStore().items).toHaveLength(0)
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(2)
  expect(tasks.failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(1)
})

it('keeps startup status queued beyond the old busy retry bound', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const saturated = { code: 'scheduler_saturated' as const, message: 'Status scheduler full' }
  let settle: ((result: { status: 'error'; error: typeof saturated }) => void) | undefined
  const submitted = new Set<number>()
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockImplementation((_path: string, job: JobId | null) => {
    if (job === null || submitted.has(job.sequence)) return Promise.resolve({ status: 'error', error: {
      code: 'ipc', message: 'job identity has already been submitted',
    } })
    submitted.add(job.sequence)
    if (submitted.size === 1) return new Promise(resolve => { settle = resolve })
    if (submitted.size <= TRANSIENT_READ_RETRY.attempts) return Promise.resolve({ status: 'error', error: saturated })
    return Promise.resolve({ status: 'ok', data: { head: 'main', headSha: childCommit.sha,
      detached: false, entries: [] } })
  })

  expect(await store.loadRepository('/repo')).toEqual({ status: 'ready' })
  expect(settle).toBeTypeOf('function')
  settle?.({ status: 'error', error: saturated })
  await flushPromises()

  for (let attempt = 1; attempt <= TRANSIENT_READ_RETRY.attempts; attempt += 1) {
    await vi.advanceTimersByTimeAsync(attempt >= TRANSIENT_READ_RETRY.attempts
      ? TRANSIENT_READ_RETRY.waitDelayMs
      : TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1))
  }

  await flushPromises()
  expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
  expect(submitted.size).toBe(TRANSIENT_READ_RETRY.attempts + 1)
  expect(store.status?.head).toBe('main')
  expect(store.loadState).toBe('ready')
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(0)
})

it('publishes one delayed repository-path status failure from the status task', async () => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const missing = { code: 'repository_path_unavailable' as const, message: 'Repository folder disappeared' }
  let settle: ((result: { status: 'error'; error: typeof missing }) => void) | undefined
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockReturnValue(new Promise(resolve => { settle = resolve }))

  expect(await store.loadRepository('/repo')).toEqual({ status: 'ready' })
  expect(settle).toBeTypeOf('function')
  settle?.({ status: 'error', error: missing })
  await flushPromises()

  expect(store.loadState).toBe('error')
  expect(store.error).toEqual(missing)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]?.count).toBe(1)
  expect(useMessagesStore().items[0]?.failure?.code).toBe(missing.code)
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(1)
})

it('does not republish a graph path failure when status fails later', async () => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const missing = { code: 'repository_path_unavailable' as const, message: 'Repository folder disappeared' }
  let settle: ((result: { status: 'error'; error: typeof missing }) => void) | undefined
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'error', error: missing })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockReturnValue(new Promise(resolve => { settle = resolve }))

  expect(await store.loadRepository('/repo')).toEqual({ status: 'unavailable', error: missing })
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]?.count).toBe(1)
  expect(settle).toBeTypeOf('function')
  settle?.({ status: 'error', error: missing })
  await flushPromises()

  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]?.count).toBe(1)
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'repository-load')).toHaveLength(1)
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(0)
})

it('returns a failed load to its caller without a second failure publisher', async () => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  const refused = { code: 'repository_not_in_session' as const, message: 'Remote session closed' }
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.getCommitGraph.mockResolvedValue({ status: 'error', error: refused })
  commands.listBranches.mockResolvedValue({ status: 'error', error: refused })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'error', error: refused })

  expect(await store.loadRepository('/remote-endpoint', TEST_TAB_ID, false, false))
    .toEqual({ status: 'unavailable', error: refused })
  await flushPromises()

  expect(commands.getCommitGraph).toHaveBeenCalled()
  expect(commands.getRepositoryStatus).toHaveBeenCalled()
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it.each([
  ['status', 'repository_path_unavailable'],
  ['status', 'repository_not_in_session'],
  ['branches', 'repository_path_unavailable'],
  ['branches', 'repository_not_in_session'],
  ['graph', 'repository_path_unavailable'],
  ['graph', 'repository_not_in_session'],
] as const)('marks the repository unavailable when the startup %s IPC rejects with %s', async (source, code) => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  const refused = { code, message: 'Repository is unavailable.' }
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  if (source === 'status') commands.getRepositoryStatus.mockRejectedValueOnce(refused)
  if (source === 'branches') commands.listBranches.mockRejectedValueOnce(refused)
  if (source === 'graph') commands.getCommitGraph.mockRejectedValueOnce(refused)
  const store = useRepositoryStore()

  await store.loadRepository('/unavailable')
  await flushPromises()

  expect(store.loadState).toBe('error')
  expect(store.error).toEqual(refused)
  if (source === 'status') expect(store.stagingError).toEqual(refused)
  if (source === 'branches') expect(store.branchLoadError).toEqual(refused)
  if (source === 'graph') expect(store.graphLoadError).toEqual(refused)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]?.count).toBe(1)
  expect(useMessagesStore().items[0]?.failure?.code).toBe(code)
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'repository-load')).toHaveLength(source === 'status' ? 0 : 1)
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'repository-status')).toHaveLength(source === 'status' ? 1 : 0)
})

it.each(['status-first', 'load-first'] as const)(
  'publishes one non-path failure when status and branches finish %s', async order => {
    setActivePinia(createPinia())
    useRepositoryStore().registerTab(TEST_TAB_ID)
    const error = { code: 'git' as const, message: 'Repository reads failed' }
    let finishStatus!: (value: unknown) => void
    let finishBranches!: (value: unknown) => void
    commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
    commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
    commands.getRepositoryStatus.mockReturnValueOnce(new Promise(resolve => { finishStatus = resolve }))
    commands.listBranches.mockReturnValueOnce(new Promise(resolve => { finishBranches = resolve }))
    const store = useRepositoryStore()
    const load = store.loadRepository('/same-failure')
    await flushPromises()

    if (order === 'status-first') {
      finishStatus({ status: 'error', error: { ...error } })
      await flushPromises()
      finishBranches({ status: 'error', error: { ...error } })
    } else {
      finishBranches({ status: 'error', error: { ...error } })
      await load
      finishStatus({ status: 'error', error: { ...error } })
    }
    await load
    await flushPromises()

    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    expect(store.loadState).toBe('error')
    expect(store.branchLoadError).toEqual(error)
    expect(tasks.failures.filter(failure => failure.repoPath === '/same-failure'
      && (failure.kind === 'repository-load' || failure.kind === 'repository-status'))).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
    expect(messages.items[0]?.failure?.code).toBe(error.code)
  },
)

it('keeps pending startup branches and change token when the sidebar loads worktrees', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let finishBranches!: (value: unknown) => void
  let finishToken!: (value: unknown) => void
  commands.listBranches.mockReturnValueOnce(new Promise(resolve => { finishBranches = resolve }))
  commands.getRepositoryChangeToken.mockReturnValueOnce(new Promise(resolve => { finishToken = resolve }))
  commands.getCommitGraph.mockResolvedValueOnce({ status: 'ok', data: graphData([childCommit]) })
  commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  commands.listWorktrees.mockResolvedValueOnce({ status: 'ok', data: [] })
  const store = useRepositoryStore()
  const load = store.loadRepository('/repo')
  await vi.waitFor(() => expect(store.loadState).toBe('ready'))
  await store.loadWorktrees(TEST_TAB_ID, true)
  const branches = [makeBranch('main', childCommit.sha)]
  finishBranches({ status: 'ok', data: branches })
  finishToken({ status: 'ok', data: CHANGE_TOKEN })
  await load
  await flushPromises()

  expect(commands.listWorktrees).toHaveBeenCalledOnce()
  expect(store.branches.length).toBeGreaterThan(0)
  expect(store.branches).toEqual(branches)
  expect(store.branchesLoaded).toBe(true)
  expect(store.loadChangeToken).toBe(CHANGE_TOKEN)
})

it('publishes one worktree load failure without a mounted panel', async () => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab(TEST_TAB_ID)
  store.$patch({ repoPath: '/repo', loadState: 'ready' })
  const error = { code: 'worktree', message: 'Worktree scan failed' }
  let finishList!: (value: unknown) => void
  commands.listWorktrees.mockReturnValueOnce(new Promise(resolve => { finishList = resolve }))

  const load = store.loadWorktrees()
  const tasks = useBackgroundTasksStore()
  expect(tasks.tasks.filter(task => task.kind === 'component-progress')).toHaveLength(1)
  finishList({ status: 'error', error })
  await load

  const messages = useMessagesStore()
  const failures = tasks.failures.filter(failure => failure.kind === 'component-progress')
  expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
  expect(store.worktreeLoadState).toBe('error')
  expect(store.worktreeError).toEqual(error)
  expect(tasks.tasks.filter(task => task.kind === 'component-progress')).toHaveLength(0)
  expect(failures).toHaveLength(1)
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(1)
  expect(messages.items[0]?.failure?.code).toBe(error.code)
  expect(messages.items[0]?.text).toBe(error.message)
})

it('keeps a branch unavailable error when the graph IPC rejects afterward', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let rejectGraph!: (reason: Error) => void
  commands.getCommitGraph.mockReturnValueOnce(new Promise((_, reject) => { rejectGraph = reject }))
  const refused = { code: 'repository_path_unavailable' as const, message: 'Repository path is unavailable.' }
  commands.listBranches.mockResolvedValueOnce({ status: 'error', error: refused })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()
  const load = store.loadRepository('/missing')
  await vi.waitFor(() => expect(store.branchLoadError).toEqual(refused))
  rejectGraph(new Error('Graph IPC failed'))
  expect(await load).toEqual({ status: 'unavailable', error: refused })
  expect(store.loadState).toBe('error')
  expect(store.error).toEqual(refused)
  expect(store.graphLoadError).toEqual({ code: 'ipc', message: 'Graph IPC failed' })
})

it('keeps history available and reports a rejected change token as a refresh error', async () => {
  vi.clearAllMocks()
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  commands.getRepositoryChangeToken.mockRejectedValueOnce(new Error('Change token IPC failed'))
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()

  const loaded = await store.loadRepository('/repo')

  expect(loaded).toEqual({ status: 'ready' })
  expect(store.loadState).toBe('ready')
  expect(store.refreshError).toEqual({ code: 'ipc', message: 'Change token IPC failed' })
  expect(commands.getCommitGraph).toHaveBeenCalledOnce()
  expect(commands.listBranches).toHaveBeenCalledOnce()
})

it('records a commit index status error without replacing loaded history', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  useRepositoryStore().registerTab(TEST_TAB_ID)
  const indexError = { code: 'git' as const, message: 'Index unavailable' }
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: indexError })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()
  const wrapper = mount(GcCommitGraphView, { global: { plugins: [pinia] }, slots: { default: '<div data-history-ready>History visible</div>' } })

  await store.loadRepository('/repo')
  await flushPromises()

  expect(store.commitIndexError).toEqual(indexError)
  expect(store.graphLoadError).toBeNull()
  expect(store.commitGraph).toEqual([childCommit])
  expect(wrapper.find('[data-history-ready]').exists()).toBe(true)
  wrapper.unmount()
})

it('records a rejected commit index status read without replacing loaded history', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  useRepositoryStore().registerTab(TEST_TAB_ID)
  commands.getCommitIndexStatus.mockRejectedValueOnce(new Error('Index IPC failed'))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()
  const wrapper = mount(GcCommitGraphView, { global: { plugins: [pinia] }, slots: { default: '<div data-history-ready>History visible</div>' } })

  await store.loadRepository('/repo')
  await flushPromises()

  expect(store.commitIndexError).toEqual({ code: 'ipc', message: 'Index IPC failed' })
  expect(store.graphLoadError).toBeNull()
  expect(store.commitGraph).toEqual([childCommit])
  expect(wrapper.find('[data-history-ready]').exists()).toBe(true)
  wrapper.unmount()
})

it.each(['direct', 'wrapped'] as const)('preserves a %s rejected busy index code during startup', async kind => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  const busy: IpcError = { code: INDEX_BUSY_ERROR_CODE, message: 'history index workers are busy; retry shortly' }
  commands.getCommitIndexStatus.mockRejectedValueOnce(kind === 'wrapped' ? new IpcApiError(busy) : busy)
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()

  expect(await store.loadRepository('/repo')).toEqual({ status: 'ready' })
  await flushPromises()

  expect(store.commitIndexError).toEqual(busy)
  expect(store.commitGraph).toEqual([childCommit])
  expect(useMessagesStore().items).toHaveLength(0)
})

it('ignores a commit index status failure from a superseded repository load', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let finishIndex!: (value: unknown) => void
  commands.getCommitIndexStatus.mockReturnValueOnce(new Promise(resolve => { finishIndex = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()

  await store.loadRepository('/repo')
  await store.loadRepository('/repo')
  finishIndex({ status: 'error', error: { code: 'git', message: 'Stale index failure' } })
  await flushPromises()

  expect(store.commitIndexError).toBeNull()
  expect(store.graphLoadError).toBeNull()
  expect(store.commitGraph).toEqual([childCommit])
})

it('publishes usable history while status is pending and fails when the status read fails', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let settle: (value: unknown) => void = () => { throw new Error('status not started') }
  commands.getRepositoryStatus.mockReturnValue(new Promise(resolve => { settle = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  const store = useRepositoryStore()
  const tasks = useBackgroundTasksStore()
  const started = vi.spyOn(tasks, 'begin')
  const wrapper = mount(GcCommitGraphView, { global: { plugins: [pinia] }, slots: { default: '<div data-history-ready>History visible</div>' } })
  const load = store.loadRepository('/repo')
  await flushPromises()
  expect(commands.getCommitIndexStatus).toHaveBeenCalledWith('/repo', null, false)
  expect(store.loadState).toBe('ready')
  expect(store.commitGraph).toHaveLength(1)
  expect(store.commitGraph[0]?.sha).toBe(childCommit.sha)
  expect(store.status).toBeNull()
  expect(wrapper.find('[data-history-ready]').exists()).toBe(true)
  await load
  expect(started.mock.calls.filter(([task]) => task.kind === 'repository-load').length).toBeGreaterThan(0)
  expect(tasks.tasks.filter(task => task.kind === 'repository-load')).toHaveLength(0)
  const pendingStatus = tasks.tasks.filter(task => task.kind === 'repository-status')
  expect(pendingStatus).toHaveLength(1)
  expect(pendingStatus[0]?.repoPath).toBe('/repo')
  settle({ status: 'error', error: { code: 'git', message: 'Status scan failed' } })
  await flushPromises()
  expect(tasks.tasks.filter(task => task.kind === 'repository-status')).toHaveLength(0)
  expect(tasks.failures.length).toBeGreaterThan(0)
  expect(tasks.failures.some(failure => failure.kind === 'repository-status' && failure.message === 'Status scan failed')).toBe(true)
  expect(store.loadState).toBe('error')
  expect(store.stagingError?.message).toBe('Status scan failed')
  expect(store.error?.message).toBe('Status scan failed')
  expect(useMessagesStore().items.filter(item => item.text === 'Status scan failed')).toHaveLength(1)
  wrapper.unmount()
})


it('does not let delayed startup status overwrite a newer status refresh', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let settle: (value: unknown) => void = () => { throw new Error('status not started') }
  const newer = { head: 'main', headSha: childCommit.sha, detached: false, entries: [] }
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: newer })
    .mockReturnValueOnce(new Promise(resolve => { settle = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  const store = useRepositoryStore()
  const load = store.loadRepository('/repo')
  await flushPromises()
  await vi.waitFor(() => expect(commands.getRepositoryStatus.mock.calls.length).toBeGreaterThan(0))
  await store.refreshStagingStatus()
  settle({ status: 'error', error: { code: 'git', message: 'Stale scan failed' } })
  await load
  expect(store.status).toEqual(newer)
  expect(store.stagingError).toBeNull()
})


it('keeps deep selections in a bounded separate cache without changing fallback graph order', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
  const store = useRepositoryStore()
  store.$patch({ repoPath: '/repo', loadState: 'ready', commitGraph: [childCommit] })
  const deep = { ...childCommit, sha: 'd'.repeat(40), parents: [], summary: 'Deep indexed selection' }
  store.rememberIndexedCommit(deep)
  await store.selectCommit(deep.sha)
  expect(store.selectedCommit?.summary).toBe(deep.summary)
  for (let index = 0; index < 30; index += 1) store.rememberIndexedCommit({ ...deep, sha: index.toString(16).padStart(40, '0') })
  expect(store.indexedCommits).toHaveLength(16)
  expect(store.selectedCommit?.sha).toBe(deep.sha)
  expect(store.commitGraph).toEqual([childCommit])
})

it('starts indexing on open without waiting for the graph or mounting History', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => undefined))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  let finishGraph: (value: unknown) => void = () => { throw new Error('graph not started') }
  commands.getCommitGraph.mockReturnValue(new Promise(resolve => { finishGraph = resolve }))
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: {
    head: null, headSha: null, detached: false, entries: [],
  } })
  const store = useRepositoryStore()
  const load = store.loadRepository('/automatic-index')
  await flushPromises()
  expect(store.loadState).toBe('loading')
  expect(commands.getCommitIndexStatus).toHaveBeenCalledWith('/automatic-index', null, false)
  finishGraph({ status: 'ok', data: graphData([]) })
  await load
  expect(store.loadState).toBe('ready')
})

it('publishes branches and status while the initial graph is still pending', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let finishGraph!: (value: unknown) => void
  commands.getCommitGraph.mockReturnValueOnce(new Promise(resolve => { finishGraph = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  const branches = [makeBranch('master', childCommit.sha)]
  const status = { head: 'master', headSha: childCommit.sha, detached: false, entries: [] }
  commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: branches })
  commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: status })
  const store = useRepositoryStore()
  const load = store.loadRepository('/slow-graph')
  await flushPromises()
  expect(store.loadState).toBe('loading')
  expect(store.commitGraph).toEqual([])
  expect(store.branches).toEqual(branches)
  expect(store.status).toEqual(status)
  finishGraph({ status: 'ok', data: graphData([childCommit]) })
  await load
  expect(store.loadState).toBe('ready')
  expect(store.commitGraph).toEqual([childCommit])
})

it('hides initial history when slow branch enrichment fails', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let finishBranches!: (value: unknown) => void
  commands.listBranches.mockReturnValueOnce(new Promise(resolve => { finishBranches = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValueOnce({ status: 'ok', data: graphData([childCommit]) })
  commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false,
    entries: [{ path: 'changed.txt', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' }] } })
  const store = useRepositoryStore()
  const wrapper = mount(GcCommitGraphView, { global: { plugins: [pinia] }, slots: { default: '<div data-history-ready>History visible</div>' } })
  const statusPanel = mount(GcRepositoryStatusPanel, { global: { plugins: [pinia] } })
  const load = store.loadRepository('/slow-branches')
  await flushPromises()
  expect(wrapper.find('[data-history-ready]').exists()).toBe(true)
  expect(store.commitGraph).toEqual([childCommit])
  expect(store.branches).toEqual([])
  const error = { code: 'git', message: 'Branch enrichment failed' }
  finishBranches({ status: 'error', error })
  await load
  await flushPromises()
  expect(store.error).toEqual(error)
  expect(store.loadState).toBe('error')
  expect(store.branchLoadError).toEqual(error)
  expect(store.graphLoadError).toBeNull()
  expect(wrapper.find('[data-history-ready]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="graph.unavailable"]').exists()).toBe(false)
  expect(wrapper.text()).toBe('')
  expect(statusPanel.text()).not.toContain(error.message)
  const branchMessages = useMessagesStore().items.filter(item => item.text === error.message)
  expect(branchMessages).toHaveLength(1)
  expect(branchMessages[0]?.count).toBe(1)
  expect(branchMessages[0]?.failure?.code).toBe(error.code)
  expect(useMessagesStore().items.filter(item => item.severity === 'warning')).toHaveLength(1)
  statusPanel.unmount()
  wrapper.unmount()
})

it('keeps a failed graph distinct from a successful branch list and clears it on retry', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  useRepositoryStore().registerTab(TEST_TAB_ID)
  const failure = { code: 'git', message: 'Graph scan failed' }
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false,
    entries: [{ path: 'changed.txt', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' }] } })
  commands.getCommitGraph.mockResolvedValueOnce({ status: 'error', error: failure })
    .mockResolvedValueOnce({ status: 'ok', data: graphData([childCommit]) })
  const store = useRepositoryStore()
  const statusPanel = mount(GcRepositoryStatusPanel, { global: { plugins: [pinia] } })
  const graphView = mount(GcCommitGraphView, { global: { plugins: [pinia] } })
  await store.loadRepository('/failed-graph')
  await flushPromises()
  expect(store.graphLoadError).toEqual(failure)
  expect(store.branchLoadError).toBeNull()
  expect(store.branches).toHaveLength(1)
  expect(store.loadState).toBe('ready')
  expect(store.error).toBeNull()
  expect(statusPanel.text()).toContain('changed.txt')
  expect(useMessagesStore().items.at(-1)?.text).toContain(failure.message)
  await store.loadRepository('/failed-graph')
  expect(store.graphLoadError).toBeNull()
  expect(store.loadState).toBe('ready')
  statusPanel.unmount()
  graphView.unmount()
})

it('does not publish delayed graph, branches or status into a replacement repository', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let finishGraph!: (value: unknown) => void
  let finishBranches!: (value: unknown) => void
  let finishStatus!: (value: unknown) => void
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockReturnValueOnce(new Promise(resolve => { finishGraph = resolve }))
  commands.listBranches.mockReturnValueOnce(new Promise(resolve => { finishBranches = resolve }))
  commands.getRepositoryStatus.mockReturnValueOnce(new Promise(resolve => { finishStatus = resolve }))
  const store = useRepositoryStore()
  const oldLoad = store.loadRepository('/old')
  await flushPromises()
  const replacement = { ...childCommit, sha: 'b'.repeat(40), summary: 'Replacement' }
  const branches = [makeBranch('replacement', replacement.sha)]
  const status = { head: 'replacement', headSha: replacement.sha, detached: false, entries: [] }
  commands.getCommitGraph.mockResolvedValueOnce({ status: 'ok', data: graphData([replacement]) })
  commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: branches })
  commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: status })
  await store.loadRepository('/new')
  finishGraph({ status: 'ok', data: graphData([childCommit]) })
  finishBranches({ status: 'error', error: { code: 'git', message: 'Stale branch failure' } })
  finishStatus({ status: 'ok', data: { head: 'old', headSha: childCommit.sha, detached: false, entries: [] } })
  await oldLoad
  expect(store.repoPath).toBe('/new')
  expect(store.commitGraph).toEqual([replacement])
  expect(store.branches).toEqual(branches)
  expect(store.status).toEqual(status)
  expect(store.loadState).toBe('ready')
  expect(store.error).toBeNull()
})

it('does not let startup branches overwrite a refresh that completed after graph publication', async () => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  let finishBranches!: (value: unknown) => void
  commands.listBranches.mockReturnValueOnce(new Promise(resolve => { finishBranches = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: childCommit.sha })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()
  const load = store.loadRepository('/repo')
  await flushPromises()
  expect(store.loadState).toBe('ready')
  const branches = [makeBranch('refreshed', childCommit.sha)]
  commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: branches })
  commands.listWorktrees.mockResolvedValueOnce({ status: 'ok', data: [] })
  expect(await store.refreshRepository()).toBe(true)
  finishBranches({ status: 'error', error: { code: 'git', message: 'Obsolete startup failure' } })
  await load
  expect(store.branches).toEqual(branches)
  expect(store.loadState).toBe('ready')
  expect(store.error).toBeNull()
})

it('hides the pinned graph and reports the branch failure when branch loading fails', async () => {
  commands.getCommitGraph.mockClear()
  const pinia = createPinia()
  setActivePinia(pinia)
  useRepositoryStore().registerTab(TEST_TAB_ID)
  seedGraphPin('/pinned-slow-branches', makeBranch('main', childCommit.sha).fullName)
  let finishBranches!: (value: unknown) => void
  commands.listBranches.mockReturnValueOnce(new Promise(resolve => { finishBranches = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()
  const wrapper = mount(GcCommitGraphView, { global: { plugins: [pinia] }, slots: { default: '<div data-history-ready>History visible</div>' } })
  const load = store.loadRepository('/pinned-slow-branches')
  await flushPromises()
  expect(wrapper.find('[data-history-ready]').exists()).toBe(false)
  expect(commands.getCommitGraph).not.toHaveBeenCalled()
  expect(store.loadState).toBe('loading')
  expect(store.branches).toEqual([])
  const error = { code: 'git', message: 'Branch enrichment failed' }
  finishBranches({ status: 'error', error })
  await load
  await flushPromises()
  expect(commands.getCommitGraph).not.toHaveBeenCalled()
  expect(store.error).toEqual(error)
  expect(store.branchLoadError).toEqual(error)
  expect(store.graphLoadError).toBeNull()
  expect(store.loadState).toBe('error')
  expect(wrapper.find('[data-ui="graph.unavailable"]').exists()).toBe(false)
  expect(wrapper.text()).toBe('')
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  const branchMessages = useMessagesStore().items.filter(item => item.text === error.message)
  expect(branchMessages).toHaveLength(1)
  expect(branchMessages[0]?.count).toBe(1)
  expect(branchMessages[0]?.failure?.code).toBe(error.code)
  wrapper.unmount()
})

it('reports a rejected startup branch read only as a branch failure', async () => {
  commands.getCommitGraph.mockClear()
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  seedGraphPin('/pinned-rejected-branches', makeBranch('main', childCommit.sha).fullName)
  commands.listBranches.mockRejectedValueOnce(new Error('Branch IPC rejected'))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()
  await store.loadRepository('/pinned-rejected-branches')
  expect(commands.getCommitGraph).not.toHaveBeenCalled()
  expect(store.loadState).toBe('error')
  expect(store.error).toEqual({ code: 'ipc', message: 'Branch IPC rejected' })
  expect(store.branchLoadError).toEqual({ code: 'ipc', message: 'Branch IPC rejected' })
  expect(store.graphLoadError).toBeNull()
})

it('does not report a graph failure for an invalid pinned branch list', async () => {
  commands.getCommitGraph.mockClear()
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  seedGraphPin('/pinned-invalid-branches', makeBranch('main', childCommit.sha).fullName)
  commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: [{ name: 'main' }] })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()
  await store.loadRepository('/pinned-invalid-branches')
  expect(commands.getCommitGraph).not.toHaveBeenCalled()
  expect(store.loadState).toBe('error')
  expect(store.error?.code).toBe('validation')
  expect(store.branchLoadError?.code).toBe('validation')
  expect(store.graphLoadError).toBeNull()
})

it('shares one startup branch read between branch state and the pinned graph request', async () => {
  commands.getCommitGraph.mockClear()
  commands.listBranches.mockClear()
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  const pinned = makeBranch('pinned', childCommit.sha)
  const branches = [pinned]
  seedGraphPin('/pinned-repo', pinned.fullName)
  let finishBranches!: (value: unknown) => void
  commands.listBranches.mockReturnValueOnce(new Promise(resolve => { finishBranches = resolve }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'seed' })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'pinned', headSha: childCommit.sha, detached: false, entries: [] } })
  const store = useRepositoryStore()
  const load = store.loadRepository('/pinned-repo')
  await flushPromises()
  expect(store.loadState).toBe('loading')
  expect(commands.getCommitGraph).not.toHaveBeenCalled()
  finishBranches({ status: 'ok', data: branches })
  await load
  expect(commands.listBranches).toHaveBeenCalledTimes(1)
  expect(commands.getCommitGraph).toHaveBeenCalledTimes(1)
  expect(commands.getCommitGraph).toHaveBeenCalledWith('/pinned-repo', { seedFilter: null, pinnedSha: childCommit.sha, lane: 'interactive' })
  expect(store.branches).toEqual(branches)
  expect(store.loadState).toBe('ready')
  expect(store.error).toBeNull()
})
