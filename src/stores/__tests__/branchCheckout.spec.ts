import { graphData } from '@/tests/support/graphData'
import { installLazyFileResponses } from '@/stores/__tests__/lazyDiffFixtures'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { markRaw, toRaw } from 'vue'

import { childCommit, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { SWITCHER_COPY } from '@/constants/repositorySwitchers'
import { SHELL_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import type { RepositoryStatus } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  checkoutBranch: vi.fn(), getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(),
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), getWorktreeStates: vi.fn(), listDiffFiles: vi.fn(), getDiffFile: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const repoPath = '/repo'
const main = { ...makeBranch('main', rootCommit.sha), fullName: 'refs/heads/main', isHead: true }
const topic = { ...makeBranch('topic', childCommit.sha), fullName: 'refs/heads/topic' }
const status: RepositoryStatus = { head: 'main', headSha: rootCommit.sha, detached: false, entries: [] }
const outcome = { headOid: childCommit.sha, branchName: 'topic', refusalReason: null }
const worktree = { path: repoPath, branchName: 'topic', headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}

const TEST_TAB_ID = 'repository-test-tab'

beforeEach(() => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  vi.resetAllMocks()
  installLazyFileResponses(commands.listDiffFiles, commands.getDiffFile)
  localStorage.clear()
  commands.checkoutBranch.mockResolvedValue({ status: 'ok', data: outcome })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit, rootCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [{ ...main, isHead: false }, { ...topic, isHead: true }] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { ...status, head: 'topic', headSha: childCommit.sha } })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: rootCommit.sha })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [worktree] })
  commands.getWorktreeState.mockResolvedValue({ status: 'ok', data: { worktree, cleanupRecovery: [], isCurrent: true, status: { ...status, head: 'topic', headSha: childCommit.sha } } })
  commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => ({ status: 'ok', data: paths.map(path => ({ path, state: { worktree, cleanupRecovery: [], isCurrent: true, status: { ...status, head: 'topic', headSha: childCommit.sha } }, error: null })) }))
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
})

function ready() {
  const store = useRepositoryStore()
  store.$patch({ repoPath, loadState: 'ready', branches: [main, topic], commitGraph: [childCommit, rootCommit], status,
    selectedSha: rootCommit.sha, selectedPath: 'after.ts', commitDiffFiles: markRaw([diffFile]), commitDiffLoadState: 'ready',
    diffFiles: markRaw([diffFile]), diffLoadState: 'ready',
  })
  return store
}

describe('branch checkout store action', () => {
  it('checks out a local ref and adopts a fresh repository snapshot on success', async () => {
    const store = ready()
    const generation = store.loadGeneration
    expect(store.localBranches.length).toBeGreaterThan(0)
    expect(await store.checkoutBranch(topic.fullName)).toBe(true)
    expect(commands.checkoutBranch).toHaveBeenCalledTimes(1)
    expect(commands.checkoutBranch).toHaveBeenCalledWith(repoPath, { target: topic.fullName })
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(1)
    expect(commands.getCommitGraph).toHaveBeenCalledWith(repoPath, { seedFilter: null, pinnedSha: null, lane: 'interactive' })
    expect(commands.listBranches).toHaveBeenCalledTimes(1)
    expect(commands.listBranches).toHaveBeenCalledWith(repoPath)
    expect(commands.getRepositoryStatus).toHaveBeenCalledTimes(1)
    expect(commands.getRepositoryStatus).toHaveBeenCalledWith(repoPath, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(store.loadGeneration).toBeGreaterThan(generation)
    expect(store.currentBranch?.name).toBe('topic')
    expect(store.status?.headSha).toBe(childCommit.sha)
    expect(store.selectedSha).toBeNull()
    expect(store.selectedPath).toBeNull()
    expect(store.commitDiffFiles).toHaveLength(0)
    expect(store.worktreeRows).toHaveLength(1)
    expect(store.worktreeRows[0]!.state?.worktree.branchName).toBe('topic')
    expect(commands.getWorktreeStates).toHaveBeenCalledTimes(1)
    expect(store.branchCheckoutError).toBeNull()
    expect(store.branchCheckoutPending).toBe(false)
  })

  it.each(['typed refusal', 'rejection', 'outcome refusal'] as const)('preserves selection and diff on %s', async failure => {
    const store = ready()
    const graph = store.commitGraph
    const commitDiff = store.commitDiffFiles
    const workingDiff = store.diffFiles
    if (failure === 'typed refusal') commands.checkoutBranch.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'checkout_refused: dirty files' } })
    if (failure === 'rejection') commands.checkoutBranch.mockRejectedValue(new Error('IPC disconnected'))
    if (failure === 'outcome refusal') commands.checkoutBranch.mockResolvedValue({ status: 'ok', data: { ...outcome, refusalReason: 'dirtyWorktree' } })
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(store.branchCheckoutError?.code).toBe(failure === 'rejection' ? 'ipc' : 'git')
    expect(useMessagesStore().items.filter(item => item.key.includes('branch-checkout'))).toHaveLength(1)
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(store.selectedPath).toBe('after.ts')
    expect(store.commitGraph).toBe(graph)
    expect(store.commitDiffFiles).toBe(commitDiff)
    expect(store.diffFiles).toBe(workingDiff)
    expect(store.currentBranch?.name).toBe('main')
    expect(store.branchCheckoutPending).toBe(false)
    expect(commands.getCommitGraph).not.toHaveBeenCalled()
  })

  it('publishes one failure when a graph ref checkout is refused', async () => {
    const store = ready()
    store.worktreeLoadState = 'ready'
    const message = 'checkout_refused: dirty files'
    commands.checkoutBranch.mockResolvedValue({ status: 'error', error: { code: 'git', message } })
    const contextKey = 'graph-ref-checkout'
    const request = { repositoryKey: repoPath, contextKey, sha: childCommit.sha,
      fullName: topic.fullName, worktreePath: null }

    expect(store.localBranches.length).toBeGreaterThan(0)
    expect(await store.actOnGraphRef(request, 'switch', contextKey, vi.fn(), () => true))
      .toEqual({ failure: message, selectedSha: null })
    expect(commands.checkoutBranch).toHaveBeenCalledTimes(1)
    const messages = useMessagesStore().items.filter(item => item.text === message)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.count).toBe(1)
  })

  it('reloads the changed checkout after a post-checkout hook failure', async () => {
    const store = ready()
    const hookError = { code: 'worktree', message: 'post-checkout hook failed' }
    commands.checkoutBranch.mockResolvedValue({ status: 'error', error: hookError })

    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(commands.getCommitGraph).toHaveBeenCalledWith(repoPath, { seedFilter: null, pinnedSha: null, lane: 'interactive' })
    expect(store.currentBranch?.name).toBe('topic')
    expect(store.status?.headSha).toBe(childCommit.sha)
    expect(store.branchCheckoutError).toEqual(hookError)
    expect(store.branchCheckoutPending).toBe(false)
  })

  it('rejects duplicate pending requests without dispatching another checkout', async () => {
    const store = ready()
    const request = deferred<unknown>()
    commands.checkoutBranch.mockReturnValue(request.promise)
    const first = store.checkoutBranch(topic.fullName)
    expect(store.branchCheckoutPending).toBe(true)
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(commands.checkoutBranch).toHaveBeenCalledTimes(1)
    request.resolve({ status: 'error', error: { code: 'git', message: 'Refused' } })
    expect(await first).toBe(false)
    expect(store.branchCheckoutPending).toBe(false)
  })

  it.each(['', 'topic', 'refs/heads/missing', 'refs/tags/topic'])('refuses unavailable or non-local target %s before IPC', async target => {
    const store = ready()
    store.branches.push({ ...topic, name: 'origin/topic', fullName: 'refs/remotes/origin/topic', kind: 'remoteBranch', remoteName: 'origin' },
      { ...topic, fullName: 'refs/tags/topic', kind: 'tag' })
    expect(store.branches.length).toBeGreaterThan(store.localBranches.length)
    expect(await store.checkoutBranch(target)).toBe(false)
    expect(store.branchCheckoutError).toEqual({ code: 'validation', message: SWITCHER_COPY.invalid })
    expect(commands.checkoutBranch).not.toHaveBeenCalled()
    expect(store.selectedSha).toBe(rootCommit.sha)
  })

  it('resolves a remote-tracking target onto its existing local branch before IPC', async () => {
    const store = ready()
    store.branches.push({ ...topic, name: 'origin/topic', fullName: 'refs/remotes/origin/topic', kind: 'remoteBranch', remoteName: 'origin', isHead: false })
    expect(store.branches.filter(branch => branch.kind === 'remoteBranch')).toHaveLength(1)
    expect(store.localBranches.some(branch => branch.name === 'topic')).toBe(true)
    expect(await store.checkoutBranch('refs/remotes/origin/topic')).toBe(true)
    expect(commands.checkoutBranch).toHaveBeenCalledTimes(1)
    expect(commands.checkoutBranch).toHaveBeenCalledWith(repoPath, { target: topic.fullName })
    expect(store.branchCheckoutError).toBeNull()
    expect(store.currentBranch?.fullName).toBe(topic.fullName)
  })

  it('checks out a remote-only branch through its remote ref and verifies the created local branch', async () => {
    const store = ready()
    const remote = { ...topic, name: 'origin/feature', fullName: 'refs/remotes/origin/feature', kind: 'remoteBranch' as const, remoteName: 'origin', isHead: false }
    const created = { ...makeBranch('feature', childCommit.sha), fullName: 'refs/heads/feature', isHead: true }
    store.branches.push(remote)
    expect(store.branches.map(toRaw)).toContain(remote)
    expect(store.localBranches.some(branch => branch.name === 'feature')).toBe(false)
    const featureWorktree = { ...worktree, branchName: 'feature' }
    const featureStatus = { ...status, head: 'feature', headSha: childCommit.sha }
    commands.checkoutBranch.mockResolvedValue({ status: 'ok', data: { ...outcome, branchName: 'feature' } })
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [{ ...main, isHead: false }, created] })
    commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: featureStatus })
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [featureWorktree] })
    commands.getWorktreeState.mockResolvedValue({ status: 'ok', data: { worktree: featureWorktree, cleanupRecovery: [], isCurrent: true, status: featureStatus } })
    commands.getWorktreeStates.mockImplementation(async (_repo: string, paths: string[]) => ({ status: 'ok', data: paths.map(path => ({ path, state: { worktree: featureWorktree, cleanupRecovery: [], isCurrent: true, status: featureStatus }, error: null })) }))
    expect(await store.checkoutBranch(remote.fullName)).toBe(true)
    expect(commands.checkoutBranch).toHaveBeenCalledWith(repoPath, { target: 'refs/remotes/origin/feature' })
    expect(store.localBranches.map(branch => branch.fullName)).toContain('refs/heads/feature')
    expect(store.currentBranch?.fullName).toBe('refs/heads/feature')
    expect(store.branchCheckoutError).toBeNull()
  })

  it('refuses a remote default-branch pointer with a distinct message', async () => {
    const store = ready()
    store.branches.push({ ...topic, name: 'origin/HEAD', fullName: 'refs/remotes/origin/HEAD', kind: 'remoteBranch', remoteName: 'origin', isHead: false })
    expect(store.branches.filter(branch => branch.kind === 'remoteBranch')).toHaveLength(1)
    expect(await store.checkoutBranch('refs/remotes/origin/HEAD')).toBe(false)
    expect(store.branchCheckoutError).toEqual({ code: 'validation', message: SWITCHER_COPY.remoteHead })
    expect(commands.checkoutBranch).not.toHaveBeenCalled()
  })

  it('surfaces a typed busy refusal when another checkout is still running', async () => {
    const store = ready()
    const request = deferred<unknown>()
    commands.checkoutBranch.mockReturnValue(request.promise)
    const first = store.checkoutBranch(topic.fullName)
    expect(store.branchCheckoutPending).toBe(true)
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(store.branchCheckoutError).toEqual({ code: 'validation', message: SWITCHER_COPY.busy })
    request.resolve({ status: 'error', error: { code: 'git', message: 'Refused' } })
    expect(await first).toBe(false)
  })

  it('refuses before IPC when no repository is open', async () => {
    const store = useRepositoryStore()
    store.$patch({ loadState: 'ready', branches: [main, topic] })
    expect(store.repoPath).toBeNull()
    expect(store.localBranches.length).toBeGreaterThan(0)
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(store.branchCheckoutError).toEqual({ code: 'validation', message: SWITCHER_COPY.noRepositoryOpen })
    expect(commands.checkoutBranch).not.toHaveBeenCalled()
  })

  it('clears a previous repository checkout failure when opening another repository', async () => {
    const store = ready()
    commands.checkoutBranch.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Refusal in old repository' } })
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(store.branchCheckoutError).not.toBeNull()
    await store.loadRepository('/another-repository')
    expect(store.repoPath).toBe('/another-repository')
    expect(store.branchCheckoutError).toBeNull()
  })

  it('leaves the current branch and its selection unchanged without IPC', async () => {
    const store = ready()
    expect(await store.checkoutBranch(main.fullName)).toBe(true)
    expect(commands.checkoutBranch).not.toHaveBeenCalled()
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(store.selectedPath).toBe('after.ts')
  })

  it('ignores a completion after another repository has loaded', async () => {
    const store = ready()
    const request = deferred<unknown>()
    commands.checkoutBranch.mockReturnValue(request.promise)
    const checkout = store.checkoutBranch(topic.fullName)
    await store.loadRepository('/new-repo')
    store.selectedSha = childCommit.sha
    store.selectedPath = 'new-file.ts'
    const graph = store.commitGraph
    request.resolve({ status: 'ok', data: outcome })
    expect(await checkout).toBe(false)
    expect(store.repoPath).toBe('/new-repo')
    expect(store.commitGraph).toBe(graph)
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.selectedPath).toBe('new-file.ts')
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(1)
    expect(commands.getCommitGraph).toHaveBeenCalledWith('/new-repo', { seedFilter: null, pinnedSha: null, lane: 'interactive' })
  })

  it('does not report success when a newer load of the same repository supersedes its reload', async () => {
    const store = ready()
    const oldReload = deferred<unknown>()
    commands.getCommitGraph.mockReturnValueOnce(oldReload.promise)
    const checkout = store.checkoutBranch(topic.fullName)
    await vi.waitFor(() => expect(commands.getCommitGraph).toHaveBeenCalledTimes(1))
    await store.loadRepository(repoPath)
    store.selectedSha = childCommit.sha
    const generation = store.loadGeneration
    oldReload.resolve({ status: 'ok', data: graphData([rootCommit]) })
    expect(await checkout).toBe(false)
    expect(store.loadGeneration).toBe(generation)
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.commitGraph).toEqual([childCommit, rootCommit])
  })

  it('reports that checkout succeeded but the subsequent refresh failed', async () => {
    const store = ready()
    commands.getCommitGraph.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Graph unavailable after checkout' } })
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(commands.checkoutBranch).toHaveBeenCalledTimes(1)
    expect(store.loadState).toBe('ready')
    expect(store.graphLoadError?.message).toBe('Graph unavailable after checkout')
    expect(store.branchCheckoutError).toEqual({ code: 'ipc', message: SWITCHER_COPY.refreshFailed })
    expect(store.branchCheckoutPending).toBe(false)
  })

  it.each([
    { ...outcome, branchName: 'unexpected-branch' },
    { ...outcome, headOid: null },
    { ...outcome, headOid: 'invalid' },
  ])('rejects an invalid successful outcome before clearing the current view', async data => {
    const store = ready()
    const graph = store.commitGraph
    commands.checkoutBranch.mockResolvedValue({ status: 'ok', data })
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(store.branchCheckoutError).toEqual({ code: 'validation', message: SHELL_COPY.invalidDto })
    expect(store.commitGraph).toBe(graph)
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(commands.getCommitGraph).not.toHaveBeenCalled()
  })

  it('reports unavailable worktree metadata after the branch has already switched', async () => {
    const store = ready()
    commands.listWorktrees.mockResolvedValue({ status: 'error', error: { code: 'worktree', message: 'Worktree metadata unavailable' } })
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(store.loadState).toBe('ready')
    expect(store.currentBranch?.name).toBe('topic')
    expect(store.worktreeLoadState).toBe('error')
    expect(store.branchCheckoutError?.message).toBe(SWITCHER_COPY.worktreeRefreshFailed)
    expect(store.branchCheckoutPending).toBe(false)
  })

  it('reports a branch changed again during reload instead of claiming the requested branch is active', async () => {
    const store = ready()
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [main, topic] })
    commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: status })
    expect(await store.checkoutBranch(topic.fullName)).toBe(false)
    expect(store.currentBranch?.name).toBe('main')
    expect(store.branchCheckoutError).toEqual({ code: 'git', message: SWITCHER_COPY.changedDuringReload })
  })
})
