import { graphData } from '@/tests/support/graphData'
import { installLazyFileResponses } from '@/stores/__tests__/lazyDiffFixtures'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { childCommit, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import type { BranchRef, CommitNode, DiffFile, RepositoryStatus, Worktree } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), listDiffFiles: vi.fn(), getDiffFile: vi.fn(),
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), getWorktreeStates: vi.fn(),
  issueJobSequence: vi.fn(), getRepositoryChangeToken: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useRepositoryStore } = await import('@/stores/repository')
const { useWorkspaceStore } = await import('@/stores/workspace')

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'
const LINKED_WORKTREE = '/Volumes/repos/next-git-gui-release'

const FIRST_BRANCH: BranchRef = { ...makeBranch('main', childCommit.sha), isHead: true }
const SECOND_BRANCH: BranchRef = { ...makeBranch('trunk', rootCommit.sha), isHead: true }
const FIRST_STATUS: RepositoryStatus = { head: 'main', headSha: childCommit.sha, detached: false, entries: [] }
const SECOND_STATUS: RepositoryStatus = { head: 'trunk', headSha: rootCommit.sha, detached: false, entries: [] }
const FIRST_DIFF: DiffFile = { ...diffFile, oldPath: 'first/before.ts', newPath: 'first/after.ts' }
const SECOND_DIFF: DiffFile = { ...diffFile, oldPath: 'second/before.ts', newPath: 'second/after.ts' }

interface RefreshPlan {
  graph: CommitNode[]
  branches: BranchRef[]
  status: RepositoryStatus
  worktrees: Worktree[]
}

function worktreeAt(path: string, branchName: string): Worktree {
  return { path, branchName, headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }
}

function openTabs() {
  const workspace = useWorkspaceStore()
  const store = useRepositoryStore()
  const first = workspace.openRepositoryTab(FIRST_REPO)
  store.$patch({
    repoPath: FIRST_REPO, loadState: 'ready', commitGraph: [childCommit, rootCommit], branches: [FIRST_BRANCH],
    status: FIRST_STATUS, selectedSha: childCommit.sha, diffFiles: [FIRST_DIFF], diffLoadState: 'ready',
    worktreeRows: [{ worktree: worktreeAt(FIRST_REPO, 'main'), state: null, error: null }], worktreeLoadState: 'ready',
  })
  const second = workspace.openRepositoryTab(SECOND_REPO)
  store.$patch({
    repoPath: SECOND_REPO, loadState: 'ready', commitGraph: [rootCommit], branches: [SECOND_BRANCH],
    status: SECOND_STATUS, selectedSha: rootCommit.sha, diffFiles: [SECOND_DIFF], diffLoadState: 'ready',
    worktreeRows: [{ worktree: worktreeAt(SECOND_REPO, 'trunk'), state: null, error: null }], worktreeLoadState: 'ready',
  })
  workspace.activateTab(first)

  expect(store.activeTabId).toBe(first)
  expect(store.repoPath).toBe(FIRST_REPO)
  expect(store.commitGraph.length).toBeGreaterThan(0)
  expect(store.diffFiles.length).toBeGreaterThan(0)
  expect(store.worktreeRows.length).toBeGreaterThan(0)
  expect(store.tabStates[second]?.repoPath).toBe(SECOND_REPO)
  expect(store.tabStates[second]?.commitGraph.length).toBeGreaterThan(0)
  expect(store.tabStates[second]?.diffFiles.length).toBeGreaterThan(0)
  expect(store.tabStates[second]?.worktreeRows.length).toBeGreaterThan(0)
  expect(store.diffFiles.map((file) => file.newPath)).not.toEqual(store.tabStates[second]?.diffFiles.map((file) => file.newPath))
  return { workspace, store, first, second }
}

function gatedDiff() {
  const gate = { release: (): void => undefined }
  const opened = new Promise<void>((resolve) => { gate.release = resolve })
  commands.listDiffFiles.mockImplementation(async () => {
    await opened
    return { status: 'ok', data: [diffFile] }
  })
  return gate
}

function gatedRefresh(plans: Record<string, RefreshPlan>) {
  const gate = { release: (): void => undefined }
  const opened = new Promise<void>((resolve) => { gate.release = resolve })
  const gated = <T>(pick: (plan: RefreshPlan) => T) => async (repoPath: string) => {
    await opened
    const plan = plans[repoPath]
    if (plan === undefined) return { status: 'error', error: { code: 'repo', message: repoPath } }
    return { status: 'ok', data: pick(plan) }
  }
  commands.getCommitGraph.mockImplementation(gated((plan) => graphData(plan.graph)))
  commands.listBranches.mockImplementation(gated((plan) => plan.branches))
  commands.getRepositoryStatus.mockImplementation(gated((plan) => plan.status))
  commands.listWorktrees.mockImplementation(gated((plan) => plan.worktrees))
  commands.getWorktreeState.mockImplementation(async (repoPath: string, path: string) => {
    const plan = plans[repoPath]
    const worktree = plan?.worktrees.find((candidate) => candidate.path === path)
    if (plan === undefined || worktree === undefined) return { status: 'error', error: { code: 'worktree', message: path } }
    return { status: 'ok', data: { worktree, cleanupRecovery: [], isCurrent: worktree.path === repoPath, status: plan.status } }
  })
  commands.getWorktreeStates.mockImplementation(async (repoPath: string, paths: string[]) => {
    const plan = plans[repoPath]
    if (plan === undefined) return { status: 'error', error: { code: 'repo', message: repoPath } }
    return { status: 'ok', data: paths.map(path => {
      const worktree = plan.worktrees.find(candidate => candidate.path === path)
      if (worktree === undefined) return { path, state: null, error: path, unavailableReason: 'missing' }
      return { path, state: { worktree, cleanupRecovery: [], isCurrent: path === repoPath, status: plan.status }, error: null }
    }) }
  })
  return gate
}

const REFRESHED_FIRST: RefreshPlan = {
  graph: [childCommit],
  branches: [FIRST_BRANCH],
  status: FIRST_STATUS,
  worktrees: [worktreeAt(FIRST_REPO, 'main'), worktreeAt(LINKED_WORKTREE, 'release')],
}
const REFRESHED_SECOND: RefreshPlan = {
  graph: [rootCommit, childCommit],
  branches: [SECOND_BRANCH],
  status: SECOND_STATUS,
  worktrees: [worktreeAt(SECOND_REPO, 'trunk')],
}

let jobSequence = 0

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  jobSequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: childCommit.sha })
  installLazyFileResponses(commands.listDiffFiles, commands.getDiffFile)
  localStorage.clear()
})

describe('repository tab isolation', () => {
  it('parks a late diff in its own tab instead of the tab that became active', async () => {
    const { workspace, store, first, second } = openTabs()
    const gate = gatedDiff()

    const pending = store.loadDiff()
    workspace.activateTab(second)
    gate.release()
    await pending

    const parked = Object.keys(store.tabStates)
    expect(parked).toEqual([first])
    expect(store.activeTabId).toBe(second)
    expect(store.repoPath).toBe(SECOND_REPO)
    expect(store.diffFiles.map((file) => file.newPath)).toEqual([SECOND_DIFF.newPath])
    expect(store.tabStates[first]?.diffFiles.map((file) => file.newPath)).toEqual([diffFile.newPath])
    expect(store.tabStates[first]?.diffLoadState).toBe('ready')
  })

  it('surfaces the parked response when its tab is activated again', async () => {
    const { workspace, store, first, second } = openTabs()
    const gate = gatedDiff()

    store.resetDiff()
    const pending = store.loadDiff()
    workspace.activateTab(second)
    gate.release()
    await pending
    workspace.activateTab(first)

    expect(store.activeTabId).toBe(first)
    expect(store.repoPath).toBe(FIRST_REPO)
    expect(store.diffFiles.map((file) => file.newPath)).toEqual([diffFile.newPath])
    expect(store.diffLoadState).toBe('ready')
    expect(Object.keys(store.tabStates)).toEqual([second])
  })

  it('drops a response that its own tab superseded while the tab was inactive', async () => {
    const { workspace, store, first, second } = openTabs()
    const gate = gatedDiff()

    const pending = store.loadDiff()
    workspace.activateTab(second)
    store.resetDiff(first)
    gate.release()
    await pending

    expect(Object.keys(store.tabStates)).toEqual([first])
    expect(store.tabStates[first]?.diffFiles).toHaveLength(0)
    expect(store.tabStates[first]?.diffLoadState).toBe('idle')
    expect(store.diffFiles.map((file) => file.newPath)).toEqual([SECOND_DIFF.newPath])
  })

  it('drops a response whose tab was closed through the workspace store while it was in flight', async () => {
    const { workspace, store, first, second } = openTabs()
    const gate = gatedDiff()

    const pending = store.loadDiff()
    workspace.activateTab(second)
    workspace.closeTab(first)
    gate.release()
    await pending

    expect(Object.keys(store.tabStates)).toHaveLength(0)
    expect(Object.keys(store.tabHandles)).toHaveLength(0)
    expect(store.activeTabId).toBe(second)
    expect(store.repoPath).toBe(SECOND_REPO)
    expect(store.diffFiles.map((file) => file.newPath)).toEqual([SECOND_DIFF.newPath])
  })

  it('parks a late refresh in its own tab instead of the tab that became active', async () => {
    const { workspace, store, first, second } = openTabs()
    const gate = gatedRefresh({ [FIRST_REPO]: REFRESHED_FIRST, [SECOND_REPO]: REFRESHED_SECOND })

    const pending = store.refreshRepository()
    workspace.activateTab(second)
    gate.release()

    expect(await pending).toBe(true)
    expect(store.activeTabId).toBe(second)
    expect(store.repoPath).toBe(SECOND_REPO)
    expect(store.commitGraph.map((commit) => commit.sha)).toEqual([rootCommit.sha])
    expect(store.worktreeRows.map((row) => row.worktree.path)).toEqual([SECOND_REPO])
    expect(store.refreshState).toBe('idle')
    expect(store.refreshRevision).toBe(0)
    expect(store.tabStates[first]?.refreshState).toBe('ready')
    expect(store.tabStates[first]?.refreshRevision).toBe(1)
    expect(store.tabStates[first]?.commitGraph.map((commit) => commit.sha)).toEqual([childCommit.sha])
    expect(store.tabStates[first]?.worktreeRows.map((row) => row.worktree.path)).toEqual([FIRST_REPO, LINKED_WORKTREE])
    expect(store.tabStates[first]?.worktreeRows.every((row) => row.error === null)).toBe(true)
  })

  it('drops a refresh whose tab was closed through the workspace store while it was in flight', async () => {
    const { workspace, store, first, second } = openTabs()
    const gate = gatedRefresh({ [FIRST_REPO]: REFRESHED_FIRST, [SECOND_REPO]: REFRESHED_SECOND })

    const pending = store.refreshRepository()
    workspace.activateTab(second)
    workspace.closeTab(first)
    gate.release()

    expect(await pending).toBe(false)
    expect(Object.keys(store.tabStates)).toHaveLength(0)
    expect(Object.keys(store.tabHandles)).toHaveLength(0)
    expect(store.activeTabId).toBe(second)
    expect(store.commitGraph.map((commit) => commit.sha)).toEqual([rootCommit.sha])
    expect(store.worktreeRows.map((row) => row.worktree.path)).toEqual([SECOND_REPO])
    expect(store.refreshState).toBe('idle')
    expect(store.refreshRevision).toBe(0)
  })

  it('dedupes a concurrent refresh per tab and leaves a parked tab free to refresh in parallel', async () => {
    const { store, first, second } = openTabs()
    const gate = gatedRefresh({ [FIRST_REPO]: REFRESHED_FIRST, [SECOND_REPO]: REFRESHED_SECOND })

    const firstRefresh = store.refreshRepository(first)
    const deduped = store.refreshRepository(first)
    const secondRefresh = store.refreshRepository(second)

    await vi.waitFor(() => expect(commands.listBranches).toHaveBeenCalledTimes(2))
    const dispatchedBeforeSettling = commands.listBranches.mock.calls.map((call) => call[0])
    expect(dispatchedBeforeSettling.length).toBeGreaterThan(0)
    expect(dispatchedBeforeSettling).toEqual([FIRST_REPO, SECOND_REPO])
    expect(secondRefresh).not.toBe(firstRefresh)
    gate.release()
    const [firstResult, dedupedResult, secondResult] = await Promise.all([firstRefresh, deduped, secondRefresh])
    expect(dedupedResult).toBe(firstResult)
    expect(firstResult).toBe(true)
    expect(secondResult).toBe(true)
    const dispatchedRepos = commands.getCommitGraph.mock.calls.map((call) => call[0])
    expect(dispatchedRepos.length).toBeGreaterThan(0)
    expect(dispatchedRepos).toEqual([FIRST_REPO, SECOND_REPO])
    expect(store.refreshRevision).toBe(1)
    expect(store.commitGraph.map((commit) => commit.sha)).toEqual([childCommit.sha])
    expect(store.tabStates[second]?.refreshRevision).toBe(1)
    expect(store.tabStates[second]?.commitGraph.map((commit) => commit.sha)).toEqual([rootCommit.sha, childCommit.sha])
  })

  it('dedupes an unattached refresh under the unattached key while no tab is registered', async () => {
    const store = useRepositoryStore()
    store.$patch({
      repoPath: FIRST_REPO, loadState: 'ready', commitGraph: [childCommit, rootCommit], branches: [FIRST_BRANCH],
      status: FIRST_STATUS, selectedSha: childCommit.sha,
    })
    const gate = gatedRefresh({ [FIRST_REPO]: REFRESHED_FIRST })

    expect(store.activeTabId).toBeNull()
    expect(Object.keys(store.tabStates)).toHaveLength(0)
    const pending = store.refreshRepository()
    const deduped = store.refreshRepository()

    await vi.waitFor(() => expect(commands.listBranches).toHaveBeenCalledTimes(1))
    const dispatchedBeforeSettling = commands.listBranches.mock.calls.length
    expect(dispatchedBeforeSettling).toBeGreaterThan(0)
    expect(dispatchedBeforeSettling).toBe(1)
    gate.release()

    const [pendingResult, dedupedResult] = await Promise.all([pending, deduped])
    expect(dedupedResult).toBe(pendingResult)
    expect(pendingResult).toBe(true)
    expect(commands.getCommitGraph).toHaveBeenCalledTimes(1)
    expect(store.refreshRevision).toBe(1)
    expect(store.commitGraph.map((commit) => commit.sha)).toEqual([childCommit.sha])
    expect(store.worktreeRows.map((row) => row.worktree.path)).toEqual([FIRST_REPO, LINKED_WORKTREE])
  })

  it('keeps the generation counters out of the workspace tab record', () => {
    const { workspace, store, first } = openTabs()
    const record = workspace.tabFor(first)

    expect(record).not.toBeNull()
    const snapshot: Record<string, unknown> = { ...record }
    const recordKeys = Object.keys(snapshot)
    expect(recordKeys.length).toBeGreaterThan(0)
    expect(recordKeys.some((key) => key.endsWith('Generation'))).toBe(false)

    const before = store.diffGeneration
    store.resetDiff()
    expect(store.diffGeneration).toBe(before + 1)
    expect({ ...workspace.tabFor(first) }).toEqual(snapshot)
  })

  it('advances activeTabEpoch on every activation and never revisits a prior value', () => {
    const { workspace, store, first, second } = openTabs()
    const openTabCount = workspace.tabs.length
    const activations: Array<() => void> = [
      () => workspace.activateTab(second),
      () => workspace.activateTab(first),
      () => workspace.activateTab(second),
      () => workspace.closeTab(second),
    ]
    const seen = [store.activeTabEpoch]

    for (const activation of activations) {
      activation()
      seen.push(store.activeTabEpoch)
    }

    expect(activations.length).toBeGreaterThan(openTabCount)
    expect(seen).toHaveLength(activations.length + 1)
    for (let index = 1; index < seen.length; index += 1) {
      expect(seen[index]).toBeGreaterThan(seen[index - 1])
    }
    expect(new Set(seen).size).toBe(seen.length)
  })
})
