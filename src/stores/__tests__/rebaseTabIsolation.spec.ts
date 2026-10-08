import { graphData } from '@/tests/support/graphData'
import { installLazyFileResponses } from '@/stores/__tests__/lazyDiffFixtures'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import type { RebaseExecution, RebasePlan } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  buildRebasePlan: vi.fn(), parseRebasePlan: vi.fn(), executeRebasePlan: vi.fn(), continueRebasePlan: vi.fn(),
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(),
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), listDiffFiles: vi.fn(), getDiffFile: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useRebaseStore } = await import('@/stores/rebase')
const { useRepositoryStore } = await import('@/stores/repository')
const { useWorkspaceStore } = await import('@/stores/workspace')

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'
const THIRD_REPO = '/Volumes/repos/dashboard-workspace'

const PLAN: RebasePlan = {
  upstreamOid: 'base', headOid: 'head',
  steps: [{ action: 'pick', commitOid: childCommit.sha, message: null }],
}
const EXECUTED: RebaseExecution = { sequencerHeadOid: 'replayed-head', appliedStepCount: 1, pause: null }

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  installLazyFileResponses(commands.listDiffFiles, commands.getDiffFile)
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryStatus.mockResolvedValue({
    status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] },
  })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: rootCommit.sha })
})

function openTwoTabs() {
  const workspace = useWorkspaceStore()
  const repository = useRepositoryStore()
  const rebase = useRebaseStore()
  const first = workspace.openRepositoryTab(FIRST_REPO)
  repository.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
  const second = workspace.openRepositoryTab(SECOND_REPO)
  repository.$patch({ repoPath: SECOND_REPO, loadState: 'ready' })
  workspace.activateTab(first)
  return { workspace, repository, rebase, first, second }
}

function gatedExecution() {
  const gate = { release: (): void => undefined }
  const opened = new Promise<void>((resolve) => { gate.release = resolve })
  commands.parseRebasePlan.mockImplementation(async (_repoPath: string, plan: RebasePlan) => (
    { status: 'ok', data: plan }
  ))
  commands.executeRebasePlan.mockImplementation(async () => {
    await opened
    return { status: 'ok', data: EXECUTED }
  })
  return gate
}

describe('rebase tab bookkeeping isolation', () => {
  it('registers a matching tab identity across the workspace and rebase stores without touching sessions', () => {
    const { workspace, rebase, first, second } = openTwoTabs()

    expect(rebase.resolveTab(first)).toBe(first)
    expect(rebase.resolveTab(second)).toBe(second)
    expect(workspace.tabFor(first)).not.toBeNull()
  })

  it('closing an inactive tab preserves the active tab\'s registration', () => {
    const { workspace, rebase, first, second } = openTwoTabs()

    const activeAfterClose = workspace.closeTab(second)

    expect(activeAfterClose).toBe(first)
    expect(rebase.resolveTab(first)).toBe(first)
    expect(rebase.resolveTab(second)).toBeNull()
  })

  it('closing the active tab hands off to the right neighbour, else left, else null', () => {
    const workspace = useWorkspaceStore()
    const repository = useRepositoryStore()
    const rebase = useRebaseStore()
    const first = workspace.openRepositoryTab(FIRST_REPO)
    repository.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
    const second = workspace.openRepositoryTab(SECOND_REPO)
    repository.$patch({ repoPath: SECOND_REPO, loadState: 'ready' })
    const third = workspace.openRepositoryTab(THIRD_REPO)
    repository.$patch({ repoPath: THIRD_REPO, loadState: 'ready' })
    workspace.activateTab(first)

    const afterFirstClose = workspace.closeTab(first)
    expect(afterFirstClose).toBe(second)
    expect(rebase.activeTabId).toBe(second)

    const afterSecondClose = workspace.closeTab(second)
    expect(afterSecondClose).toBe(third)
    expect(rebase.activeTabId).toBe(third)

    const afterThirdClose = workspace.closeTab(third)
    expect(afterThirdClose).toBeNull()
    expect(rebase.activeTabId).toBeNull()
    expect(rebase.tabs).toHaveLength(0)
  })
})

describe('rebase sessions stay pinned to repoPath, not tab id (settled by quorum)', () => {
  it('returns the identical session for a repoPath regardless of which tab is active', () => {
    const { workspace, rebase, first, second } = openTwoTabs()
    const sharedRepo = FIRST_REPO

    workspace.activateTab(first)
    const sessionWhileFirstActive = rebase.sessionFor(sharedRepo)
    sessionWhileFirstActive.upstreamOid = 'shared-base'
    sessionWhileFirstActive.plan = PLAN

    workspace.activateTab(second)
    const sessionWhileSecondActive = rebase.sessionFor(sharedRepo)

    expect(sessionWhileSecondActive).toBe(sessionWhileFirstActive)
    expect(sessionWhileSecondActive.upstreamOid).toBe('shared-base')
    expect(sessionWhileSecondActive.plan).toEqual(PLAN)
  })
})

describe('rebase completion targets the tab that started it, not whichever tab is active when it completes', () => {
  it('refreshes the repository slice of the originating tab after the user switches tabs mid-rebase', async () => {
    const { workspace, repository, rebase, first, second } = openTwoTabs()
    const session = rebase.sessionFor(FIRST_REPO)
    session.upstreamOid = 'base'
    session.headOid = 'head'
    session.plan = PLAN
    commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit, rootCommit]) })
    const gate = gatedExecution()

    const pending = rebase.executePlan(FIRST_REPO, first)
    workspace.activateTab(second)
    gate.release()
    await pending

    expect(commands.getCommitGraph).toHaveBeenCalledWith(FIRST_REPO, { seedFilter: null, pinnedSha: null, lane: 'interactive' })
    expect(repository.activeTabId).toBe(second)
    expect(repository.repoPath).toBe(SECOND_REPO)
    expect(repository.tabStates[first]?.loadState).toBe('ready')
    expect(repository.tabStates[first]?.commitGraph.map((commit) => commit.sha))
      .toEqual([childCommit.sha, rootCommit.sha])
  })

  it('does not refresh a tab whose repository no longer matches the completed rebase', async () => {
    const { workspace, repository, rebase, first, second } = openTwoTabs()
    const session = rebase.sessionFor(FIRST_REPO)
    session.upstreamOid = 'base'
    session.headOid = 'head'
    session.plan = PLAN
    const gate = gatedExecution()

    const pending = rebase.executePlan(FIRST_REPO, first)
    workspace.closeTab(first)
    gate.release()
    await pending

    expect(commands.getCommitGraph).not.toHaveBeenCalled()
    expect(repository.activeTabId).toBe(second)
    expect(repository.repoPath).toBe(SECOND_REPO)
  })

  it('does not refresh when the originating tab was closed even though a new tab reopens the same repository', async () => {
    const { workspace, repository, rebase, first } = openTwoTabs()
    const session = rebase.sessionFor(FIRST_REPO)
    session.upstreamOid = 'base'
    session.headOid = 'head'
    session.plan = PLAN
    const gate = gatedExecution()

    const pending = rebase.executePlan(FIRST_REPO, first)
    workspace.closeTab(first)
    const reopened = workspace.openRepositoryTab(FIRST_REPO)
    repository.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
    gate.release()
    await pending

    expect(commands.getCommitGraph).not.toHaveBeenCalled()
    expect(rebase.resolveTab(first)).toBeNull()
    expect(repository.activeTabId).toBe(reopened)
    expect(repository.repoPath).toBe(FIRST_REPO)
  })
})
