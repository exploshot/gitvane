import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { WORKTREE_COPY } from '@/constants/worktrees'
import { REPOSITORY_REFRESH, TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { isWorktreePruneResult, isWorktreeState, worktreeCleanupAttention, worktreeError, worktreePruneAttention } from '@/composables/useWorktrees'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError, MergeCleanupRecoveryOutcome, RepositoryStatus, Result, Worktree, WorktreeState } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), getWorktreeStates: vi.fn(), addWorktree: vi.fn(),
  removeWorktree: vi.fn(), removeWorktreeRegistration: vi.fn(), removeWorktreeWithBranch: vi.fn(),
  pruneWorktrees: vi.fn(), listAgentWorktreeLeases: vi.fn(),
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const status: RepositoryStatus = { head: 'main', headSha: null, detached: false, entries: [] }
const current: Worktree = { path: '/repo', branchName: 'main', headOid: null, locked: false, lockReason: null, prunable: false }
const linked: Worktree = { ...current, path: '/repo/linked', branchName: 'feature' }
const stale: Worktree = { ...linked, path: '/repo/stale', prunable: true }
const records = [current, linked, stale]
const failure: IpcError = { code: 'worktree', message: 'Worktree is dirty' }
const state = (worktree: Worktree): WorktreeState => ({ worktree, cleanupRecovery: [], isCurrent: worktree.path === current.path, status })
const recovery: MergeCleanupRecoveryOutcome = {
  path: '/repo/stale cleanup', status: 'requiresAttention', errorCode: 'merge_cleanup_recovery',
  detail: 'Invalid journal', recoveryCommand: ['gv', '--repo', '/repo with space', 'worktree', 'prune'],
}
const MANY_LINKED_WORKTREES = 96
const CHANGE_TOKEN = 'a'.repeat(40)
const TEST_TAB_ID = 'repository-test-tab'

beforeEach(() => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  vi.resetAllMocks()
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: records })
  commands.getWorktreeState.mockImplementation(async (_repo: string, path: string) => {
    const worktree = records.find((record) => record.path === path)
    if (worktree === undefined) throw new Error('Missing test worktree')
    return { status: 'ok', data: state(worktree) }
  })
  commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => ({
    status: 'ok', data: paths.map(path => {
      const worktree = records.find(record => record.path === path)
      if (worktree === undefined) throw new Error('Missing test worktree')
      return { path, state: state(worktree), error: null }
    }),
  }))
  commands.addWorktree.mockResolvedValue({ status: 'ok', data: state(linked) })
  commands.removeWorktree.mockResolvedValue({ status: 'ok', data: state(linked) })
  commands.removeWorktreeWithBranch.mockResolvedValue({ status: 'ok', data: state(linked) })
  commands.removeWorktreeRegistration.mockResolvedValue({ status: 'ok', data: state(linked) })
  commands.pruneWorktrees.mockResolvedValue({ status: 'ok', data: {
    cleanupRecovery: [],
    prunedRegistrations: [stale], recoveredStagedPaths: [], unrecoveredStagedPaths: [], stagedPathOutcomes: [],
  } })
  commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [] })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: status })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  localStorage.clear()
})

async function readyStore() {
  const store = useRepositoryStore()
  store.repoPath = current.path
  await store.loadWorktrees()
  expect(store.worktreeRows.length).toBeGreaterThan(0)
  expect(store.worktreeRows).toHaveLength(records.length)
  expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
  return store
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: Error) => void
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise
    reject = rejectPromise
  })
  return { promise, resolve, reject }
}

describe('repository worktree slice', () => {
  it('validates optional and populated cleanup recovery outcomes', () => {
    const withoutRecovery = { worktree: linked, isCurrent: false, status }
    const completed: MergeCleanupRecoveryOutcome = {
      path: '/repo/completed', status: 'completed', errorCode: null, detail: null, recoveryCommand: [],
    }
    expect(isWorktreeState(withoutRecovery)).toBe(true)
    expect(isWorktreeState({ ...withoutRecovery, cleanupRecovery: [completed, recovery] })).toBe(true)
    expect(isWorktreeState({ ...withoutRecovery, cleanupRecovery: [{ ...recovery, recoveryCommand: ['gv', 4] }] })).toBe(false)
    expect(isWorktreeState({ ...withoutRecovery, cleanupRecovery: [{ ...recovery, status: 'unknown' }] })).toBe(false)
    expect(isWorktreeState({ ...withoutRecovery, cleanupRecovery: [{ ...recovery, recoveryCommand: [] }] })).toBe(false)
    expect(isWorktreeState({ ...withoutRecovery, cleanupRecovery: [{ ...recovery, errorCode: 'unknown_cleanup_code' }] })).toBe(false)
    expect(isWorktreePruneResult({ prunedRegistrations: [], recoveredStagedPaths: [],
      unrecoveredStagedPaths: [], stagedPathOutcomes: [] })).toBe(true)
    expect(isWorktreePruneResult({ cleanupRecovery: [recovery], prunedRegistrations: [],
      recoveredStagedPaths: [], unrecoveredStagedPaths: [], stagedPathOutcomes: [] })).toBe(true)
    expect(isWorktreePruneResult({ cleanupRecovery: [null], prunedRegistrations: [],
      recoveredStagedPaths: [], unrecoveredStagedPaths: [], stagedPathOutcomes: [] })).toBe(false)
    expect(worktreeCleanupAttention([recovery])?.message).toContain("'gv' '--repo' '/repo with space' 'worktree' 'prune'")
    expect(worktreeCleanupAttention([{ ...recovery, recoveryCommand: ['gv', "/repo/it's here"] }])?.message)
      .toContain("'gv' '/repo/it'\"'\"'s here'")
  })

  it('escapes control characters in recovery paths, details, arguments and staged paths', () => {
    const unsafePath = '/repo/line\n\u202e'
    const unsafeDetail = 'journal\r\t\u001b\u0085\u2069'
    const unsafeRecovery = { ...recovery, path: unsafePath, detail: unsafeDetail,
      recoveryCommand: ['gv', '--repo', unsafePath, 'worktree', 'prune'] }
    const warning = worktreeCleanupAttention([unsafeRecovery])
    expect(warning?.message).toContain('/repo/line\\n\\u202E')
    expect(warning?.message).toContain('journal\\r\\t\\u001B\\u0085\\u2069')
    expect(warning?.message).toContain("'gv' '--repo' $'/repo/line\\n\\u202E' 'worktree' 'prune'")
    expect(warning?.message).not.toContain('\n')
    expect(warning?.message).not.toContain('\u202e')
    expect(isWorktreeState({ ...state(linked), cleanupRecovery: [unsafeRecovery] })).toBe(true)

    const backslashRecovery = { ...recovery, recoveryCommand: ['gv', "/repo/back\\slash\nit's"] }
    const backslashWarning = worktreeCleanupAttention([backslashRecovery])
    expect(backslashWarning?.message).toContain("'gv' $'/repo/back\\\\slash\\nit\\'s'")
    expect(backslashWarning?.message).not.toContain('\n')

    const prune = worktreePruneAttention({ cleanupRecovery: [unsafeRecovery], prunedRegistrations: [],
      recoveredStagedPaths: [], unrecoveredStagedPaths: [unsafePath],
      stagedPathOutcomes: [{ path: unsafePath, status: 'requiresAttention' }] })
    expect(prune?.message).toContain('/repo/line\\n\\u202E')
    expect(prune?.message).not.toContain('\n')
    expect(prune?.message).not.toContain('\u202e')
  })

  it('publishes recovery after a remove-with-branch result outlives its tab', async () => {
    const store = await readyStore()
    const slow = deferred<Result<WorktreeState, IpcError>>()
    commands.removeWorktreeWithBranch.mockReturnValueOnce(slow.promise)
    const action = store.removeWorktreeWithBranch(current.path, linked.path, 'feature')
    store.registerTab('another-worktree-tab')
    store.activateTab('another-worktree-tab')
    store.discardTab(TEST_TAB_ID)
    expect(store.resolveTab(TEST_TAB_ID)).toBeNull()
    store.repoPath = '/another-repo'
    slow.resolve({ status: 'ok', data: { ...state(linked), cleanupRecovery: [recovery] } })

    expect((await action).status).toBe('ok')
    const messages = useMessagesStore().items
    const warnings = messages.filter(item => item.severity === 'warning')
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.text).toContain(recovery.path)
    expect(warnings[0]?.text).toContain("'gv' '--repo' '/repo with space' 'worktree' 'prune'")
    expect(warnings[0]?.identity.subject).toContain(current.path)
    expect(messages.filter(item => item.severity === 'info')).toHaveLength(0)
  })

  it('publishes recovery after a confirmed removal outlives its tab', async () => {
    const store = await readyStore()
    const slow = deferred<Result<WorktreeState, IpcError>>()
    commands.removeWorktree.mockReturnValueOnce(slow.promise)
    store.requestWorktreeRemoval(linked.path)
    const action = store.confirmWorktreeMutation()
    store.registerTab('another-worktree-tab')
    store.activateTab('another-worktree-tab')
    store.discardTab(TEST_TAB_ID)
    expect(store.resolveTab(TEST_TAB_ID)).toBeNull()
    store.repoPath = '/another-repo'
    slow.resolve({ status: 'ok', data: { ...state(linked), cleanupRecovery: [recovery] } })

    expect(await action).toBe(false)
    const warnings = useMessagesStore().items.filter(item => item.severity === 'warning')
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.text).toContain(recovery.path)
    expect(warnings[0]?.identity.subject).toContain(current.path)
  })

  it('reports successful removal with pending cleanup recovery and its command', async () => {
    const store = await readyStore()
    commands.removeWorktree.mockResolvedValueOnce({ status: 'ok', data: { ...state(linked), cleanupRecovery: [recovery] } })

    store.requestWorktreeRemoval(linked.path)
    expect(await store.confirmWorktreeMutation()).toBe(true)

    const warnings = useMessagesStore().items.filter(item => item.severity === 'warning' && item.text.includes(recovery.path))
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.text).toContain(recovery.detail)
    expect(warnings[0]?.text).toContain("'gv' '--repo' '/repo with space' 'worktree' 'prune'")
    expect(store.worktreeError).toBeNull()
  })

  it('reports successful prune with pending cleanup recovery and its command', async () => {
    const store = await readyStore()
    commands.pruneWorktrees.mockResolvedValueOnce({ status: 'ok', data: {
      cleanupRecovery: [recovery], prunedRegistrations: [stale],
      recoveredStagedPaths: [], unrecoveredStagedPaths: [], stagedPathOutcomes: [],
    } })

    store.requestWorktreePrune()
    expect(await store.confirmWorktreeMutation()).toBe(true)

    const messages = useMessagesStore().items.filter(item => item.severity === 'warning' && item.text.includes(recovery.path))
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toContain("'gv' '--repo' '/repo with space' 'worktree' 'prune'")
    expect(store.worktreeError).toBeNull()
  })

  it('reports unattended prune cleanup recovery and its command', async () => {
    commands.pruneWorktrees.mockResolvedValueOnce({ status: 'ok', data: {
      cleanupRecovery: [recovery], prunedRegistrations: [stale],
      recoveredStagedPaths: [], unrecoveredStagedPaths: [], stagedPathOutcomes: [],
    } })

    await useRepositoryStore().pruneStaleWorktreesOnOpen('/repo')

    const messages = useMessagesStore().items.filter(item => item.severity === 'warning' && item.text.includes(recovery.path))
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toContain("'gv' '--repo' '/repo with space' 'worktree' 'prune'")
  })

  it('runs stale-worktree pruning as a background task and journals failures', async () => {
    const store = useRepositoryStore()
    await store.pruneStaleWorktreesOnOpen('/repo')
    expect(commands.pruneWorktrees).toHaveBeenCalledWith('/repo')
    commands.pruneWorktrees.mockResolvedValueOnce({ status: 'error', error: failure })
    await store.pruneStaleWorktreesOnOpen('/repo')
    const { useMessagesStore } = await import('@/stores/messages')
    expect(useMessagesStore().items.some(item => item.text === failure.message)).toBe(true)
  })

  it('reports unattended prune path outcomes in the message centre', async () => {
    const stage = '/repo/gitvane-worktree-removal-pending'
    commands.pruneWorktrees.mockResolvedValueOnce({ status: 'ok', data: {
      cleanupRecovery: [],
      prunedRegistrations: [stale], recoveredStagedPaths: [], unrecoveredStagedPaths: [stage],
      stagedPathOutcomes: [{ path: stage, status: 'requiresAttention' }],
    } })

    await useRepositoryStore().pruneStaleWorktreesOnOpen('/repo')

    expect(useMessagesStore().items.some(item => item.text.includes(stage)
      && item.failure?.code === 'worktree_prune_requires_attention')).toBe(true)
  })

  it('validates a prune result holding a depth-capped staged tree and names the reason', async () => {
    const stage = '/repo/gitvane-worktree-removal-capped'
    const capped = {
      prunedRegistrations: [stale], recoveredStagedPaths: [], unrecoveredStagedPaths: [stage],
      stagedPathOutcomes: [{ path: stage, status: 'requiresAttention', reason: 'stagedTreeDepth' }],
    }
    const roundTwoOutput = {
      ...capped,
      stagedPathOutcomes: [{ path: stage, status: 'requiresAttention' }],
      cleanupRecovery: [{
        path: stage, status: 'requiresAttention', errorCode: 'worktree_staged_deletion_failed',
        detail: 'staged tree reaches the maximum depth of 128 components', recoveryCommand: [],
      }],
    }
    expect(isWorktreePruneResult(roundTwoOutput)).toBe(false)
    expect(isWorktreePruneResult(capped)).toBe(true)
    expect(isWorktreePruneResult({
      ...capped, stagedPathOutcomes: [{ path: stage, status: 'requiresAttention', reason: 'unknown' }],
    })).toBe(false)
    commands.pruneWorktrees.mockResolvedValueOnce({ status: 'ok', data: capped })

    await useRepositoryStore().pruneStaleWorktreesOnOpen('/repo')

    const items = useMessagesStore().items
    expect(items.some(item => item.text === WORKTREE_COPY.invalid)).toBe(false)
    expect(items.some(item => item.text.includes(stage)
      && item.text.includes(WORKTREE_COPY.stagedPathReasons.stagedTreeDepth)
      && item.failure?.code === 'worktree_prune_requires_attention')).toBe(true)
  })

  it('reports confirmed prune path outcomes and reloads registrations', async () => {
    const store = await readyStore()
    const stage = '/repo/gitvane-worktree-removal-pending'
    const before = commands.listWorktrees.mock.calls.length
    commands.pruneWorktrees.mockResolvedValueOnce({ status: 'ok', data: {
      cleanupRecovery: [],
      prunedRegistrations: [stale], recoveredStagedPaths: [], unrecoveredStagedPaths: [stage],
      stagedPathOutcomes: [{ path: stage, status: 'requiresAttention' }],
    } })

    store.requestWorktreePrune()
    expect(await store.confirmWorktreeMutation()).toBe(false)

    expect(commands.listWorktrees).toHaveBeenCalledTimes(before + 1)
    expect(store.worktreeError).toBeNull()
    expect(useMessagesStore().items.some(item => item.text.includes(stage)
      && item.failure?.code === 'worktree_prune_requires_attention')).toBe(true)
  })

  it.each([
    ['listWorktrees', 'result'], ['getWorktreeStates', 'result'],
    ['listWorktrees', 'rejection'], ['getWorktreeStates', 'rejection'],
  ] as const)(
    'marks the repository unavailable when %s cannot access its path through a %s', async (command, failureMode) => {
      const store = useRepositoryStore()
      const missing: IpcError = { code: 'repository_path_unavailable', message: 'Repository path is unavailable.' }
      store.$patch({ repoPath: current.path, loadState: 'ready', status })
      expect(records.length).toBeGreaterThan(0)
      if (failureMode === 'result') commands[command].mockResolvedValueOnce({ status: 'error', error: missing })
      else commands[command].mockRejectedValueOnce(missing)

      await store.loadWorktrees()

      expect(store.loadState).toBe('error')
      expect(store.error).toEqual(missing)
      expect(store.worktreeLoadState).toBe('error')
      expect(store.worktreeRows).toHaveLength(0)
    },
  )

  it('marks the repository unavailable when a lazy worktree scan loses its path', async () => {
    const store = useRepositoryStore()
    const missing: IpcError = { code: 'repository_path_unavailable', message: 'Repository path is unavailable.' }
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    await store.loadWorktrees(null, true)
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: missing })

    await store.loadLazyWorktreeStatuses()

    expect(store.loadState).toBe('error')
    expect(store.error).toEqual(missing)
  })

  it.each(['result', 'rejection'] as const)('keeps a healthy repository open when a linked worktree blocks a full %s scan', async failureMode => {
    const store = useRepositoryStore()
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Linked worktree grant failed.' }
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    expect(records.length).toBeGreaterThan(1)
    if (failureMode === 'result') commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: refusal })
    else commands.getWorktreeStates.mockRejectedValueOnce(refusal)

    await store.loadWorktrees()

    expect(commands.getRepositoryStatus).toHaveBeenCalledWith(current.path, null)
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows).toHaveLength(records.length)
    expect(store.worktreeRows.find(row => row.worktree.path === current.path)?.state?.status).toEqual(status)
    const linkedRows = store.worktreeRows.filter(row => row.worktree.path !== current.path)
    expect(linkedRows.length).toBeGreaterThan(0)
    expect(linkedRows.every(row => row.state === null && row.error?.code === 'worktree'
      && row.error?.message === WORKTREE_COPY.unavailable)).toBe(true)
  })

  it.each(['result', 'rejection'] as const)('keeps a healthy repository open when a linked worktree blocks a lazy %s scan', async failureMode => {
    const store = useRepositoryStore()
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Linked worktree grant failed.' }
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    await store.loadWorktrees(null, true)
    expect(store.worktreeRows.length).toBeGreaterThan(1)
    if (failureMode === 'result') commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: refusal })
    else commands.getWorktreeStates.mockRejectedValueOnce(refusal)

    await store.loadLazyWorktreeStatuses()

    expect(commands.getRepositoryStatus).toHaveBeenCalledWith(current.path, null)
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.worktreeRows.find(row => row.worktree.path === current.path)?.state?.status).toEqual(status)
    const linkedRows = store.worktreeRows.filter(row => row.worktree.path !== current.path)
    expect(linkedRows.length).toBeGreaterThan(0)
    expect(linkedRows.every(row => row.state === null && row.error?.code === 'worktree'
      && row.error?.message === WORKTREE_COPY.unavailable)).toBe(true)
  })

  it('marks the repository unavailable when its status probe confirms the bulk refusal', async () => {
    const store = useRepositoryStore()
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Repository grant expired.' }
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    expect(records.length).toBeGreaterThan(1)
    commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: refusal })
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'error', error: refusal })

    await store.loadWorktrees()

    expect(store.loadState).toBe('error')
    expect(store.error).toEqual(refusal)
    expect(store.worktreeLoadState).toBe('error')
  })

  it.each(['error', 'rejection', 'invalid'] as const)('keeps the repository open when its linked-scan status probe returns %s', async outcome => {
    const store = useRepositoryStore()
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Linked worktree grant failed.' }
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    expect(records.length).toBeGreaterThan(1)
    commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: refusal })
    if (outcome === 'error') commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'error', error: failure })
    if (outcome === 'rejection') commands.getRepositoryStatus.mockRejectedValueOnce(failure)
    if (outcome === 'invalid') commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: { head: 42 } })

    await store.loadWorktrees()

    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.worktreeRows).toHaveLength(records.length)
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    expect(store.worktreeRows.every(row => row.state === null
      && row.error?.code === (outcome === 'invalid' ? 'validation' : 'worktree'))).toBe(true)
  })

  it('shares an in-flight list request between worktree callers for one repository', async () => {
    const store = useRepositoryStore()
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    const pending = deferred<Result<Worktree[], IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(pending.promise)

    const sidebar = store.loadWorktrees(null, true)
    const manager = store.loadWorktrees()
    expect(commands.listWorktrees).toHaveBeenCalledOnce()
    pending.resolve({ status: 'ok', data: records })
    await Promise.all([sidebar, manager])

    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows).toHaveLength(records.length)
  })

  it('keeps rollback failures distinct from ordinary worktree errors', () => {
    const reason = { code: 'worktree_rollback_failed', message: 'Cleanup failed' }
    expect(worktreeError(reason)).toEqual(reason)
  })

  it('keeps ignored worktree removal refusals distinct', () => {
    const reason = { code: 'worktree_remove_ignored', message: "'/repo/linked' contains 2 ignored paths" }
    expect(worktreeError(reason)).toEqual(reason)
  })

  it('lists worktrees on open without scanning their status and reuses the active status', async () => {
    const store = useRepositoryStore()
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    await store.loadWorktrees(null, true)
    expect(store.worktreeRows).toHaveLength(records.length)
    expect(store.worktreeRows.length).toBeGreaterThan(1)
    expect(commands.getWorktreeStates).not.toHaveBeenCalled()
    expect(store.worktreeRows.find(row => row.worktree.path === current.path)?.state?.status).toEqual(status)
    const inactive = store.worktreeRows.filter(row => row.worktree.path !== current.path)
    expect(inactive.length).toBeGreaterThan(0)
    expect(inactive.every(row => row.state === null && row.error === null)).toBe(true)
    await store.loadWorktrees()
    expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
    expect(store.worktreeRows.every(row => row.state !== null)).toBe(true)
  })
  it('loads all lazy statuses with one request', async () => {
    const store = useRepositoryStore()
    const pending = Array.from({ length: MANY_LINKED_WORKTREES }, (_, index) => ({
      ...linked, path: `/repo/linked-${index}`, branchName: `branch-${index}`,
    }))
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [current, ...pending] })
    let inFlight = 0
    let peak = 0
    commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => {
      inFlight += 1
      peak = Math.max(peak, inFlight)
      await Promise.resolve()
      inFlight -= 1
      return { status: 'ok', data: paths.map(path => {
        const worktree = pending.find(row => row.path === path)
        if (worktree === undefined) throw new Error(`Missing fixture: ${path}`)
        return { path, state: state(worktree), error: null }
      }) }
    })
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    await store.loadWorktrees(null, true)
    expect(store.worktreeRows.length).toBeGreaterThan(1)
    await store.loadLazyWorktreeStatuses()
    expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
    expect(commands.getWorktreeStates).toHaveBeenCalledWith(current.path, pending.map(row => row.path), 'interactive')
    expect(peak).toBe(1)
    expect(store.worktreeRows.every(row => row.state !== null)).toBe(true)
    expect(store.worktreeRows.at(-1)?.state?.worktree.path).toBe(pending.at(-1)?.path)
  })

  it('keeps another lazy worktree failure when one worktree recovers', async () => {
    const store = useRepositoryStore()
    const messages = useMessagesStore()
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    await store.loadWorktrees(null, true)
    commands.getWorktreeStates.mockResolvedValueOnce({ status: 'error', error: failure })
    await store.loadLazyWorktreeStatuses()

    const linkedKey = JSON.stringify(['worktree-status', current.path, linked.path])
    const staleKey = JSON.stringify(['worktree-status', current.path, stale.path])
    expect(messages.items).toHaveLength(2)
    expect(messages.items.map(item => item.key)).toEqual([linkedKey, staleKey])

    store.worktreeRows = store.worktreeRows.map(row => row.worktree.path === linked.path
      ? { ...row, error: null } : row)
    commands.getWorktreeStates.mockResolvedValueOnce({ status: 'ok', data: [
      { path: linked.path, state: state(linked), error: null },
    ] })
    await store.loadLazyWorktreeStatuses()

    expect(messages.items).toMatchObject([{ key: staleKey, failure: { kind: 'worktree-status' } }])
    expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.error).toBeNull()
    expect(store.worktreeRows.find(row => row.worktree.path === stale.path)?.error).toEqual(failure)
  })

  it('collects many linked states in one request and preserves row order', async () => {
    const store = useRepositoryStore()
    const linkedRows = Array.from({ length: MANY_LINKED_WORKTREES }, (_, index) => ({
      ...linked, path: `/repo/batch-${index}`, branchName: `branch-${index}`,
    }))
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [current, ...linkedRows] })
    commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => ({
      status: 'ok', data: paths.slice().reverse().map(path => {
        const worktree = linkedRows.find(row => row.path === path)
        if (worktree === undefined) throw new Error(`Missing fixture: ${path}`)
        return { path, state: state(worktree), error: null }
      }),
    }))
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    await store.loadWorktrees(null, true)
    await store.loadLazyWorktreeStatuses()
    expect(store.worktreeRows.length).toBeGreaterThan(1)
    expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
    expect(commands.getWorktreeState).not.toHaveBeenCalled()
    expect(store.worktreeRows.slice(1).map(row => row.state?.worktree.path)).toEqual(linkedRows.map(row => row.path))
  })

  it('preserves failed and invalid statuses in a full lazy load', async () => {
    const store = useRepositoryStore()
    const pending = Array.from({ length: MANY_LINKED_WORKTREES }, (_, index) => ({
      ...linked, path: `/repo/pending-${index}`,
    }))
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: pending })
    commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => ({
      status: 'ok', data: paths.map(path => {
        if (path === pending[0]!.path) return { path, state: null, error: failure.message, unavailableReason: 'missing' }
        if (path === pending[1]!.path) return { path, state: {}, error: null }
        if (path === pending[2]!.path) return { path, state: null, error: failure.message, unavailableReason: null }
        const worktree = pending.find(row => row.path === path)
        if (worktree === undefined) throw new Error(`Missing fixture: ${path}`)
        return { path, state: state(worktree), error: null }
      }),
    }))
    store.$patch({ repoPath: current.path, loadState: 'ready', status })
    await store.loadWorktrees(null, true)
    expect(store.worktreeRows.length).toBeGreaterThan(1)
    await store.loadLazyWorktreeStatuses()
    expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
    expect(store.worktreeRows[0]?.error).toBeNull()
    expect(store.worktreeRows[0]?.worktree.unavailableReason).toBe('missing')
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(2)
    expect(messages.map(({ source, text, severity }) => ({ source, text, severity }))).toEqual([
      { source: WORKTREE_COPY.heading, text: WORKTREE_COPY.invalid, severity: 'error' },
      { source: WORKTREE_COPY.heading, text: WORKTREE_COPY.unavailable, severity: 'error' },
    ])
    expect(store.worktreeRows[1]?.error?.code).toBe('validation')
    expect(store.worktreeRows[2]?.error).toEqual({ code: 'worktree', message: WORKTREE_COPY.unavailable })
    expect(store.worktreeRows.slice(3).every(row => row.state !== null)).toBe(true)
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
  })

  it.each(['reload', 'worktrees', 'tab', 'path'] as const)(
    'stops the lazy status drain when its %s owner changes', async (change) => {
      const store = useRepositoryStore()
      store.registerTab('lazy-owner')
      store.activateTab('lazy-owner')
      store.$patch({ repoPath: current.path, loadState: 'ready', status })
      await store.loadWorktrees(null, true)
      const pending = deferred<Result<{ path: string; state: WorktreeState; error: null }[], IpcError>>()
      commands.getWorktreeStates.mockReturnValue(pending.promise)
      const fill = store.loadLazyWorktreeStatuses()
      expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
      if (change === 'reload') store.loadGeneration += 1
      if (change === 'worktrees') store.worktreeGeneration += 1
      if (change === 'path') store.repoPath = '/replacement'
      if (change === 'tab') {
        store.registerTab('other-owner')
        store.activateTab('other-owner')
      }
      pending.resolve({ status: 'ok', data: [{ path: linked.path, state: state(linked), error: null }, { path: stale.path, state: state(stale), error: null }] })
      await fill
      expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
      const original = store.resolveTab('lazy-owner')
      expect(original).not.toBeNull()
      expect(original!.state.worktreeRows.length).toBeGreaterThan(1)
      expect(original!.state.worktreeRows.find(row => row.worktree.path === linked.path)?.state).toBeNull()
    },
  )

  it('hydrates only the requested lazy worktree before preparing removal', async () => {
    const store = useRepositoryStore()
    store.repoPath = current.path
    await store.loadWorktrees(null, true)
    await store.prepareWorktreeRemoval(linked.path)
    expect(commands.getWorktreeState).toHaveBeenCalledTimes(1)
    expect(commands.getWorktreeState).toHaveBeenCalledWith(current.path, linked.path)
    expect(store.worktreeConfirmation?.paths).toEqual([linked.path])
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it.each(['current', 'locked', 'error', 'invalid'] as const)('refuses removal after lazy status reports %s', async (kind) => {
    const store = useRepositoryStore()
    store.repoPath = current.path
    await store.loadWorktrees(null, true)
    const loaded = state(linked)
    if (kind === 'current') loaded.isCurrent = true
    if (kind === 'locked') loaded.worktree = { ...linked, locked: true }
    commands.getWorktreeState.mockResolvedValue(kind === 'error'
      ? { status: 'error', error: failure }
      : { status: 'ok', data: kind === 'invalid' ? state(current) : loaded })
    await store.prepareWorktreeRemoval(linked.path)
    expect(store.worktreeConfirmation).toBeNull()
    expect(store.worktreeError).not.toBeNull()
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('ignores lazy removal preparation invalidated by a worktree reload', async () => {
    const store = useRepositoryStore()
    store.repoPath = current.path
    await store.loadWorktrees(null, true)
    const pending = deferred<Result<WorktreeState, IpcError>>()
    commands.getWorktreeState.mockReturnValue(pending.promise)
    const preparation = store.prepareWorktreeRemoval(linked.path)
    await store.loadWorktrees(null, true)
    pending.resolve({ status: 'ok', data: state(linked) })
    await preparation
    expect(store.worktreeConfirmation).toBeNull()
    expect(store.worktreeRows.find(row => row.worktree.path === linked.path)?.state).toBeNull()
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('loads every worktree and its current status through IPC', async () => {
    const store = await readyStore()
    expect(store.worktreeRows.map((row) => row.worktree)).toEqual(records)
    expect(commands.getWorktreeStates).toHaveBeenCalledWith(current.path, records.map(record => record.path), 'interactive')
    for (const row of store.worktreeRows) expect(row.state).toEqual(state(row.worktree))
  })

  it('sends name, relative path and branch to add_worktree', async () => {
    const store = await readyStore()
    await store.addWorktree('linked', 'linked', 'feature')
    expect(commands.addWorktree).toHaveBeenCalledTimes(1)
    expect(commands.addWorktree).toHaveBeenCalledWith('/repo', 'linked', 'linked', 'feature')
  })

  it.each([
    ['empty name', '', 'linked', 'feature'],
    ['empty path', 'linked', '', 'feature'],
    ['empty branch', 'linked', 'linked', ''],
    ['whitespace name', '  ', 'linked', 'feature'],
    ['whitespace path', 'linked', '  ', 'feature'],
    ['whitespace branch', 'linked', 'linked', '  '],
  ])('rejects %s before calling add_worktree', async (_case, name, path, branch) => {
    const store = await readyStore()
    expect(await store.addWorktree(name, path, branch)).toBe(false)
    expect(commands.addWorktree).not.toHaveBeenCalled()
    expect(store.worktreeError).toEqual({ code: 'validation', message: WORKTREE_COPY.required })
  })

  it.each(['remove', 'prune'] as const)('%s requires confirmation and cancel issues no mutation IPC', async (kind) => {
    const store = await readyStore()
    if (kind === 'remove') store.requestWorktreeRemoval(linked.path)
    else store.requestWorktreePrune()
    expect(store.worktreeConfirmation?.kind).toBe(kind)
    expect(store.worktreeConfirmation?.paths.length).toBeGreaterThan(0)
    expect(store.worktreeConfirmation?.paths).toEqual([kind === 'remove' ? linked.path : stale.path])
    expect(commands.removeWorktree).not.toHaveBeenCalled()
    expect(commands.pruneWorktrees).not.toHaveBeenCalled()
    store.cancelWorktreeConfirmation()
    expect(await store.confirmWorktreeMutation()).toBe(false)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
    expect(commands.pruneWorktrees).not.toHaveBeenCalled()
  })

  it('keeps a removal confirmation when a refresh still finds the worktree', async () => {
    const store = await readyStore()
    store.requestWorktreeRemoval(linked.path)
    expect(store.worktreeConfirmation?.kind).toBe('remove')
    await store.loadWorktrees()
    expect(store.worktreeConfirmation?.paths).toEqual([linked.path])
    expect(await store.confirmWorktreeMutation()).toBe(true)
    expect(commands.removeWorktree).toHaveBeenCalledWith(current.path, linked.path, false)
  })

  it('cancels removal when a refresh no longer lists the worktree', async () => {
    const store = await readyStore()
    store.requestWorktreeRemoval(linked.path)
    const updated = records.filter(worktree => worktree.path !== linked.path)
    commands.listWorktrees.mockResolvedValueOnce({ status: 'ok', data: updated })
    await store.loadWorktrees()
    expect(store.worktreeConfirmation).toBeNull()
    expect(store.worktreeError?.message).toBe(WORKTREE_COPY.missing)
    expect(await store.confirmWorktreeMutation()).toBe(false)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('refuses removal of the current worktree', async () => {
    const store = await readyStore()
    store.requestWorktreeRemoval(current.path)
    expect(store.worktreeConfirmation).toBeNull()
    expect(store.worktreeError?.message).toBe(WORKTREE_COPY.protected)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it.each(['add', 'remove', 'prune'] as const)('refetches the list and states after successful %s', async (kind) => {
    const store = await readyStore()
    const before = commands.listWorktrees.mock.calls.length
    let succeeded: boolean
    if (kind === 'add') succeeded = await store.addWorktree('linked', 'linked', 'feature')
    else {
      if (kind === 'remove') store.requestWorktreeRemoval(linked.path)
      else store.requestWorktreePrune()
      succeeded = await store.confirmWorktreeMutation()
    }
    expect(succeeded).toBe(true)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(before + 1)
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    expect(commands.getWorktreeStates).toHaveBeenCalledTimes(before + 1)
    if (kind === 'remove') {
      expect(commands.removeWorktree).toHaveBeenCalledTimes(1)
      expect(commands.removeWorktree).toHaveBeenCalledWith('/repo', linked.path, false)
    }
    if (kind === 'prune') {
      expect(commands.pruneWorktrees).toHaveBeenCalledTimes(1)
      expect(commands.pruneWorktrees).toHaveBeenCalledWith('/repo')
    }
  })

  it.each(['add', 'remove', 'prune'] as const)('surfaces typed %s failure without optimistic list mutation', async (kind) => {
    const store = await readyStore()
    const before = structuredClone(records)
    const result = { status: 'error', error: failure }
    commands.addWorktree.mockResolvedValue(result)
    commands.removeWorktree.mockResolvedValue(result)
    commands.pruneWorktrees.mockResolvedValue(result)
    if (kind === 'add') await store.addWorktree('linked', 'linked', 'feature')
    else {
      if (kind === 'remove') store.requestWorktreeRemoval(linked.path)
      else store.requestWorktreePrune()
      await store.confirmWorktreeMutation()
    }
    if (kind === 'prune') {
      expect(store.worktreeError).toBeNull()
      expect(useMessagesStore().items.some(item => item.text === failure.message)).toBe(true)
    } else expect(store.worktreeError).toEqual(failure)
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    expect(store.worktreeRows.map((row) => row.worktree)).toEqual(before)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(store.worktreeMutationPending).toBe(false)
  })

  it.each(['merge_cleanup_validation', 'merge_cleanup_recovery'] as const)(
    'publishes %s removal failures without inline errors', async code => {
      const store = await readyStore()
      const error: IpcError = { code, message: 'Merge cleanup needs attention' }
      commands.removeWorktree.mockResolvedValueOnce({ status: 'error', error })

      store.requestWorktreeRemoval(linked.path)
      expect(await store.confirmWorktreeMutation()).toBe(false)

      expect(store.worktreeError).toBeNull()
      const messages = useMessagesStore().items
      expect(messages.length).toBeGreaterThan(0)
      expect(messages.some(item => item.text === error.message && item.failure?.code === code)).toBe(true)
    },
  )

  it('preserves typed rejected mutation errors', async () => {
    const store = await readyStore()
    commands.addWorktree.mockRejectedValue(failure)
    expect(await store.addWorktree('linked', 'linked', 'feature')).toBe(false)
    expect(store.worktreeError).toEqual(failure)
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    expect(store.worktreeRows.map((row) => row.worktree)).toEqual(records)
  })

  it('retains a backend refusal while an earlier worktree reload settles', async () => {
    const store = await readyStore()
    store.loadState = 'ready'
    const pendingList = deferred<Result<Worktree[], IpcError>>()
    const pending = deferred<Result<WorktreeState, IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(pendingList.promise)
    commands.addWorktree.mockReturnValueOnce(pending.promise)
    const reload = store.loadWorktrees()
    expect(store.worktreeLoadState).toBe('loading')
    const mutation = store.addWorktree('linked', '../outside', 'feature')
    expect(store.worktreeMutationPending).toBe(true)
    expect(await store.refreshRepository()).toBe(false)
    pendingList.resolve({ status: 'ok', data: records })
    await reload
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows.map(row => row.worktree)).toEqual(records)
    const refused: IpcError = { code: 'worktree', message: 'Path contains a disallowed component' }
    pending.resolve({ status: 'error', error: refused })
    expect(await mutation).toBe(false)
    expect(store.worktreeError).toEqual(refused)
    expect(store.worktreeMutationPending).toBe(false)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
  })

  it('preserves a backend refusal when an earlier worktree reload fails afterward', async () => {
    const store = await readyStore()
    const pendingList = deferred<Result<Worktree[], IpcError>>()
    const pendingMutation = deferred<Result<WorktreeState, IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(pendingList.promise)
    commands.addWorktree.mockReturnValueOnce(pendingMutation.promise)
    const reload = store.loadWorktrees()
    expect(store.worktreeLoadState).toBe('loading')
    const mutation = store.addWorktree('linked', '../outside', 'feature')
    expect(store.worktreeMutationPending).toBe(true)
    const refused: IpcError = { code: 'worktree', message: 'Path contains a disallowed component' }
    pendingMutation.resolve({ status: 'error', error: refused })
    expect(await mutation).toBe(false)
    expect(store.worktreeError).toEqual(refused)
    pendingList.resolve({ status: 'error', error: failure })
    await reload
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    expect(store.worktreeRows.map(row => row.worktree)).toEqual(records)
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeError).toEqual(refused)
    expect(store.worktreeMutationPending).toBe(false)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
  })

  it('preserves worktree rows when an earlier reload fails before a mutation refusal', async () => {
    const store = await readyStore()
    const pendingList = deferred<Result<Worktree[], IpcError>>()
    const pendingMutation = deferred<Result<WorktreeState, IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(pendingList.promise)
    commands.addWorktree.mockReturnValueOnce(pendingMutation.promise)
    const reload = store.loadWorktrees()
    const mutation = store.addWorktree('linked', '../outside', 'feature')
    pendingList.resolve({ status: 'error', error: failure })
    await reload
    const refused: IpcError = { code: 'worktree', message: 'Path contains a disallowed component' }
    pendingMutation.resolve({ status: 'error', error: refused })
    expect(await mutation).toBe(false)
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    expect(store.worktreeRows.map(row => row.worktree)).toEqual(records)
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeError).toEqual(refused)
    expect(store.worktreeMutationPending).toBe(false)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
  })

  it('reports a created worktree when a refresh supersedes the follow-up list', async () => {
    const store = await readyStore()
    const pending = deferred<Result<Worktree[], IpcError>>()
    const pendingScan = deferred<Result<{ path: string; state: WorktreeState; error: null }[], IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(pending.promise)
    commands.getWorktreeStates.mockReturnValueOnce(pendingScan.promise)
    const mutation = store.addWorktree('linked', 'linked', 'feature')
    await vi.waitFor(() => expect(commands.listWorktrees).toHaveBeenCalledTimes(2))
    const refresh = store.loadWorktrees()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
    pending.resolve({ status: 'ok', data: records })
    await vi.waitFor(() => expect(commands.getWorktreeStates).toHaveBeenCalledTimes(2))
    let mutationSettled = false
    void mutation.then(() => { mutationSettled = true })
    await Promise.resolve()
    expect(mutationSettled).toBe(false)
    pendingScan.resolve({ status: 'ok', data: records.map(worktree => ({
      path: worktree.path, state: state(worktree), error: null,
    })) })
    await refresh
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows.map(row => row.worktree)).toEqual(records)
    expect(await mutation).toBe(true)
    expect(store.worktreeRows.map(row => row.worktree)).toEqual(records)
    expect(store.worktreeMutationPending).toBe(false)
  })

  it('reports a created worktree when a repository refresh supersedes the follow-up list', async () => {
    const store = await readyStore()
    store.loadState = 'ready'
    const created = { ...linked, path: '/repo/created' }
    const pendingList = deferred<Result<Worktree[], IpcError>>()
    const scanGeneration = store.worktreeScanGeneration
    commands.addWorktree.mockResolvedValueOnce({ status: 'ok', data: state(created) })
    commands.listWorktrees.mockReturnValueOnce(pendingList.promise)
      .mockResolvedValueOnce({ status: 'ok', data: [...records, created] })

    const mutation = store.addWorktree('created', 'created', 'feature')
    await vi.waitFor(() => expect(commands.listWorktrees).toHaveBeenCalledTimes(2))
    expect(store.worktreeLoadState).toBe('loading')

    expect(await store.refreshRepository()).toBe(true)
    expect(store.worktreeScanGeneration).toBe(scanGeneration + 1)
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows.some(row => row.worktree.path === created.path)).toBe(true)

    pendingList.resolve({ status: 'ok', data: records })
    expect(await mutation).toBe(true)
    expect(store.worktreeRows.some(row => row.worktree.path === created.path)).toBe(true)
  })

  it('reports creation even when a repository refresh has failed linked rows', async () => {
    const store = await readyStore()
    store.loadState = 'ready'
    const created = { ...linked, path: '/repo/created' }
    const pendingList = deferred<Result<Worktree[], IpcError>>()
    const scanGeneration = store.worktreeScanGeneration
    commands.addWorktree.mockResolvedValueOnce({ status: 'ok', data: state(created) })
    commands.listWorktrees.mockReturnValueOnce(pendingList.promise)
      .mockResolvedValueOnce({ status: 'ok', data: [...records, created] })
    commands.getWorktreeStates.mockImplementationOnce(async (_repo: string, paths: string[]) => ({
      status: 'ok', data: paths.map(path => ({ path, state: null, error: 'unavailable' })),
    }))

    const mutation = store.addWorktree('created', 'created', 'feature')
    await vi.waitFor(() => expect(commands.listWorktrees).toHaveBeenCalledTimes(2))

    expect(await store.refreshRepository()).toBe(true)
    expect(store.worktreeScanGeneration).toBe(scanGeneration)
    expect(store.worktreeRows.some(row => row.worktree.path === created.path)).toBe(true)

    pendingList.resolve({ status: 'ok', data: records })
    expect(await mutation).toBe(true)
  })

  it('reports creation even when the superseding scan fails', async () => {
    const store = await readyStore()
    const pendingList = deferred<Result<Worktree[], IpcError>>()
    const pendingScan = deferred<Result<{ path: string; state: WorktreeState; error: null }[], IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(pendingList.promise)
    commands.getWorktreeStates.mockReturnValueOnce(pendingScan.promise)
    const mutation = store.addWorktree('linked', 'linked', 'feature')
    await vi.waitFor(() => expect(commands.listWorktrees).toHaveBeenCalledTimes(2))
    const refresh = store.loadWorktrees()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
    pendingList.resolve({ status: 'ok', data: records })
    await vi.waitFor(() => expect(commands.getWorktreeStates).toHaveBeenCalledTimes(2))
    const unavailable: IpcError = { code: 'repository_path_unavailable', message: 'Repository path is unavailable.' }
    pendingScan.resolve({ status: 'error', error: unavailable })
    await refresh
    expect(await mutation).toBe(true)
    expect(store.worktreeLoadState).toBe('error')
    expect(store.worktreeError).toEqual(unavailable)
    expect(store.worktreeMutationPending).toBe(false)
  })

  it('reports creation after a busy follow-up scan exhausts and later recovers', async () => {
    const store = await readyStore()
    store.loadState = 'ready'
    const created = { ...linked, path: '/repo/created' }
    const busy: IpcError = { code: 'repository_scope_busy', message: 'Repository metadata is changing.' }
    const priorRows = store.worktreeRows
    commands.addWorktree.mockResolvedValueOnce({ status: 'ok', data: state(created) })
    commands.listWorktrees.mockResolvedValueOnce({ status: 'error', error: busy })
      .mockResolvedValueOnce({ status: 'error', error: busy })
      .mockResolvedValueOnce({ status: 'error', error: busy })
      .mockResolvedValue({ status: 'ok', data: [...records, created] })
    commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => ({
      status: 'ok', data: paths.map(path => {
        const worktree = [...records, created].find(record => record.path === path)
        if (worktree === undefined) throw new Error('Missing test worktree')
        return { path, state: state(worktree), error: null }
      }),
    }))
    vi.useFakeTimers()
    try {
      const mutation = store.addWorktree('created', 'created', 'feature')
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * (1 + TRANSIENT_READ_RETRY.multiplier))
      expect(await mutation).toBe(true)
      expect(store.worktreeRows).toBe(priorRows)
      expect(store.worktreeRows.some(row => row.worktree.path === created.path)).toBe(false)
      expect(store.worktreeMutationPending).toBe(false)
      expect(useMessagesStore().items.some(item => item.failure?.code === busy.code)).toBe(false)

      await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.watchRetryInitialMs)
      expect(commands.listWorktrees).toHaveBeenCalledTimes(1 + TRANSIENT_READ_RETRY.attempts + 1)
      expect(store.worktreeRows.some(row => row.worktree.path === created.path)).toBe(true)
    } finally {
      vi.useRealTimers()
    }
  })

  it('reports creation when a completed scan omits the new worktree', async () => {
    const store = await readyStore()
    const created = { ...linked, path: '/repo/created' }
    commands.addWorktree.mockResolvedValueOnce({ status: 'ok', data: state(created) })

    expect(await store.addWorktree('created', 'created', 'feature')).toBe(true)
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    expect(store.worktreeRows.some(row => row.worktree.path === created.path)).toBe(false)
  })

  it('keeps the next mutation pending when an earlier follow-up list settles', async () => {
    const store = await readyStore()
    const firstList = deferred<Result<Worktree[], IpcError>>()
    const secondMutation = deferred<Result<WorktreeState, IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(firstList.promise)
    commands.addWorktree
      .mockResolvedValueOnce({ status: 'ok', data: state(linked) })
      .mockReturnValueOnce(secondMutation.promise)
    const first = store.addWorktree('first', 'first', 'first')
    await vi.waitFor(() => expect(commands.listWorktrees).toHaveBeenCalledTimes(2))
    const second = store.addWorktree('second', 'second', 'second')
    expect(store.worktreeMutationPending).toBe(true)
    firstList.resolve({ status: 'ok', data: records })
    expect(await first).toBe(true)
    expect(store.worktreeMutationPending).toBe(true)
    expect(await store.addWorktree('third', 'third', 'third')).toBe(false)
    expect(commands.addWorktree).toHaveBeenCalledTimes(2)
    secondMutation.resolve({ status: 'ok', data: state(linked) })
    expect(await second).toBe(true)
    expect(store.worktreeMutationPending).toBe(false)
  })

  it('reports the first success while a second mutation later fails', async () => {
    const store = await readyStore()
    const firstList = deferred<Result<Worktree[], IpcError>>()
    const secondMutation = deferred<Result<WorktreeState, IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(firstList.promise)
    commands.addWorktree
      .mockResolvedValueOnce({ status: 'ok', data: state(linked) })
      .mockReturnValueOnce(secondMutation.promise)
    const first = store.addWorktree('first', 'first', 'first')
    await vi.waitFor(() => expect(commands.listWorktrees).toHaveBeenCalledTimes(2))
    const second = store.addWorktree('second', 'second', 'second')
    expect(commands.addWorktree).toHaveBeenCalledTimes(2)
    firstList.resolve({ status: 'ok', data: records })
    expect(await first).toBe(true)
    secondMutation.resolve({ status: 'error', error: failure })
    expect(await second).toBe(false)
    expect(store.worktreeError).toEqual(failure)
    expect(store.worktreeMutationPending).toBe(false)
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows.map(row => row.worktree)).toEqual(records)
  })

  it('keeps prunable records visible when their missing directory prevents status loading', async () => {
    commands.getWorktreeStates.mockResolvedValue({ status: 'error', error: failure })
    const store = await readyStore()
    for (const row of store.worktreeRows) {
      expect(row.error).toEqual(failure)
      expect(row.state).toBeNull()
    }
    store.requestWorktreePrune()
    expect(store.worktreeConfirmation?.paths).toEqual([stale.path])
  })

  it('rejects malformed list data rather than treating it as empty', async () => {
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [{ path: '/bad' }] })
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    await store.loadWorktrees()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(store.worktreeLoadState).toBe('error')
    expect(store.worktreeError?.code).toBe('validation')
    expect(commands.getWorktreeStates).not.toHaveBeenCalled()
  })

  it('rejects a state for a different path and malformed status entries', async () => {
    commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => ({
      status: 'ok', data: paths.map(path => ({ path, state: { ...state(current), status: { ...status, entries: [{ path: 'broken' }] } }, error: null })),
    }))
    const store = await readyStore()
    for (const row of store.worktreeRows) {
      expect(row.state).toBeNull()
      expect(row.error?.code).toBe('validation')
    }
  })

  it.each(['success', 'error', 'rejection'] as const)('ignores superseded list %s', async (outcome) => {
    const slow = deferred<Result<Worktree[], IpcError>>()
    commands.listWorktrees.mockReturnValueOnce(slow.promise)
    const store = useRepositoryStore()
    store.repoPath = '/old'
    const oldLoad = store.loadWorktrees()
    store.repoPath = '/repo'
    await store.loadWorktrees()
    if (outcome === 'rejection') slow.reject(new Error('Old failure'))
    else slow.resolve(outcome === 'error' ? { status: 'error', error: failure } : { status: 'ok', data: [] })
    await oldLoad
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeError).toBeNull()
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    expect(store.worktreeRows.map((row) => row.worktree)).toEqual(records)
  })

  it('ignores superseded per-worktree state responses', async () => {
    const slow = deferred<Result<{ path: string; state: WorktreeState; error: null }[], IpcError>>()
    commands.getWorktreeStates.mockReturnValueOnce(slow.promise)
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    const oldLoad = store.loadWorktrees()
    await vi.waitFor(() => expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1))
    await store.loadWorktrees()
    slow.resolve({ status: 'error', error: failure })
    await oldLoad
    expect(store.worktreeRows.length).toBeGreaterThan(0)
    for (const row of store.worktreeRows) expect(row.error).toBeNull()
  })

  it('invalidates confirmations when the repository changes', async () => {
    const store = await readyStore()
    store.requestWorktreeRemoval(linked.path)
    await store.loadRepository('/other')
    expect(await store.confirmWorktreeMutation()).toBe(false)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it.each(['success', 'error', 'rejection'] as const)('ignores stale mutation %s after switching repositories', async (outcome) => {
    const store = await readyStore()
    const slow = deferred<Result<WorktreeState, IpcError>>()
    commands.addWorktree.mockReturnValueOnce(slow.promise)
    const mutation = store.addWorktree('linked', 'linked', 'feature')
    await store.loadRepository('/other')
    await store.loadWorktrees()
    const before = commands.listWorktrees.mock.calls.length
    if (outcome === 'rejection') slow.reject(new Error('Old mutation failed'))
    else slow.resolve(outcome === 'error' ? { status: 'error', error: failure } : { status: 'ok', data: state(linked) })
    expect(await mutation).toBe(false)
    expect(store.worktreeError).toBeNull()
    expect(store.repoPath).toBe('/other')
    expect(commands.listWorktrees).toHaveBeenCalledTimes(before)
    expect(store.worktreeMutationPending).toBe(false)
  })

  it('marks agent lease status unavailable instead of assuming no leases on a provider error', async () => {
    const store = await readyStore()
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'error', error: failure })
    await store.loadAgentWorktreeLeases()
    expect(store.agentWorktreeLeasesUnavailable).toBe(true)
    expect(store.agentWorktreeLeases).toEqual([])
  })

  it('marks agent lease status unavailable instead of assuming no leases when the IPC call rejects', async () => {
    const store = await readyStore()
    commands.listAgentWorktreeLeases.mockRejectedValue(new Error('transport failed'))
    await store.loadAgentWorktreeLeases()
    expect(store.agentWorktreeLeasesUnavailable).toBe(true)
  })

  it('clears agent lease unavailability once a fresh load succeeds', async () => {
    const store = await readyStore()
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'error', error: failure })
    await store.loadAgentWorktreeLeases()
    expect(store.agentWorktreeLeasesUnavailable).toBe(true)
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [] })
    await store.loadAgentWorktreeLeases()
    expect(store.agentWorktreeLeasesUnavailable).toBe(false)
  })
})
