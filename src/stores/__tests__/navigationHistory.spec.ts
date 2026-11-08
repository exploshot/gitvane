import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { REPOSITORY_SURFACES } from '@/constants/repositoryView'
import { NAVIGATION_HISTORY_LIMIT } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import type { NavigationEntry } from '@/stores/shell'
import { useShellStore } from '@/stores/shell'
import type { TabId } from '@/stores/workspace'
import { useWorkspaceStore } from '@/stores/workspace'
import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(),
  getRepositoryChangeToken: vi.fn(), listWorktrees: vi.fn(), getWorktreeState: vi.fn(), issueJobSequence: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'

const GRAPH: NavigationEntry = { view: 'repository', surface: 'graph' }
const REBASE: NavigationEntry = { view: 'repository', surface: 'rebase' }
const CONFLICTS: NavigationEntry = { view: 'repository', surface: 'conflicts' }
const COMPARE: NavigationEntry = { view: 'repository', surface: 'compare' }

interface ParkedHistory {
  past: number
  future: number
}

function parkedHistory(tabId: TabId): ParkedHistory {
  const parked = useShellStore().tabStates[tabId]
  if (parked === undefined) throw new Error(`No parked shell state for ${tabId}`)
  return { past: parked.past.length, future: parked.future.length }
}

function navigateToPullRequests(): void {
  const shell = useShellStore()
  shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface })
}

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => { resolve = done })
  return { promise, resolve }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: null, detached: false, entries: [] } })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: childCommit.sha })
  commands.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
  commands.getWorktreeState.mockResolvedValue({ status: 'ok', data: null })
})

describe('navigation history', () => {
  it('supports a sequence of navigations then travels back and forward across them', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    workspace.openRepositoryTab(FIRST_REPO)
    const entries = [GRAPH, REBASE, CONFLICTS]
    entries.forEach((entry) => shell.navigate(entry))
    expect(shell.past.length).toBe(entries.length)
    expect(shell.past.length).toBeGreaterThan(1)
    expect(shell.repositorySurface).toBe('conflicts')
    shell.goBack()
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.past.length).toBe(entries.length - 1)
    expect(shell.future.length).toBe(1)
    shell.goForward()
    expect(shell.repositorySurface).toBe('conflicts')
    expect(shell.past.length).toBe(entries.length)
    expect(shell.future.length).toBe(0)
  })

  it('moves the destination on back and forward after re-selecting the already active tab from the pull requests view', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const navigation = useRepositoryNavigation()
    const tabId = workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate(GRAPH)
    navigateToPullRequests()
    expect(shell.activeView).toBe('pullRequests')
    expect(navigation.activateTab(tabId)).toBe(true)
    expect(shell.activeView).toBe('repository')
    const pastAfterReselect = shell.past.length
    expect(pastAfterReselect).toBeGreaterThan(0)
    expect(shell.canGoBack).toBe(true)
    shell.goBack()
    expect(shell.activeView).toBe('pullRequests')
    expect(shell.past.length).toBe(pastAfterReselect - 1)
    expect(shell.canGoForward).toBe(true)
    shell.goForward()
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.past.length).toBe(pastAfterReselect)
  })

  it('records an activation on the incoming tab stack carrying the incoming tab surface', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const navigation = useRepositoryNavigation()
    const tabA = workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate(REBASE)
    const tabB = workspace.openRepositoryTab(SECOND_REPO)
    shell.navigate(CONFLICTS)
    navigateToPullRequests()
    const parkedA = parkedHistory(tabA)
    expect(parkedA.past).toBeGreaterThan(0)
    const parkedBPast = shell.past.length
    expect(parkedBPast).toBeGreaterThan(0)

    expect(navigation.activateTab(tabA)).toBe(true)

    expect(shell.activeTabId).toBe(tabA)
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.past.length).toBe(parkedA.past + 1)
    expect(parkedHistory(tabB).past).toBe(parkedBPast)
    shell.goBack()
    expect(shell.activeView).toBe('pullRequests')
    expect(shell.repositorySurface).toBe('rebase')
  })

  it('records a fresh repository load as a single entry landing on the surface the load applies', async () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const repository = useRepositoryStore()
    const navigation = useRepositoryNavigation()
    vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })
    shell.repositorySurface = 'conflicts'

    await navigation.openPath(FIRST_REPO)

    expect(workspace.tabCount).toBe(1)
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.past.length).toBe(1)
    expect(shell.future.length).toBe(0)
    shell.goBack()
    expect(shell.activeView).toBe('pullRequests')
    expect(shell.past.length).toBe(0)
  })

  it('records nothing when re-opening the path the active tab already shows', async () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const repository = useRepositoryStore()
    const navigation = useRepositoryNavigation()
    workspace.openRepositoryTab(FIRST_REPO)
    repository.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
    shell.navigate(REBASE)
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })
    const pastBefore = shell.past.length
    expect(pastBefore).toBeGreaterThan(0)

    await navigation.openPath(FIRST_REPO)

    expect(load).not.toHaveBeenCalled()
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.past.length).toBe(pastBefore)
    expect(shell.future.length).toBe(0)
  })

  it('returns the shell to pull requests through the history when the last tab closes, recording nothing', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const navigation = useRepositoryNavigation()
    const only = workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate(REBASE)
    expect(shell.past.length).toBeGreaterThan(0)

    expect(navigation.closeTab(only)).toBeNull()

    expect(shell.activeTabId).toBeNull()
    expect(shell.activeView).toBe('pullRequests')
    expect(shell.past.length).toBe(0)
    expect(shell.future.length).toBe(0)
    expect(shell.canGoBack).toBe(false)
  })

  it('records no entry when a background refresh completes, and enablement is unchanged', async () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const repository = useRepositoryStore()
    const tabId = workspace.openRepositoryTab(FIRST_REPO)
    repository.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
    shell.navigate(REBASE)
    const pastBefore = shell.past.length
    const futureBefore = shell.future.length
    const canGoBackBefore = shell.canGoBack
    const revisionBefore = repository.refreshRevision
    expect(pastBefore).toBeGreaterThan(0)
    expect(canGoBackBefore).toBe(true)
    expect(await repository.refreshRepository(tabId)).toBe(true)
    expect(repository.refreshRevision).toBeGreaterThan(revisionBefore)
    expect(shell.past.length).toBe(pastBefore)
    expect(shell.future.length).toBe(futureBefore)
    expect(shell.canGoBack).toBe(canGoBackBefore)
  })

  it('lands a refresh resolving after a tab switch on the parked tab, leaving both histories untouched', async () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const repository = useRepositoryStore()
    const tabA = workspace.openRepositoryTab(FIRST_REPO)
    repository.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
    shell.navigate(REBASE)
    const deferredGraph = deferred<unknown>()
    commands.getCommitGraph.mockReturnValueOnce(deferredGraph.promise)
    const refresh = repository.refreshRepository(tabA)
    const tabB = workspace.openRepositoryTab(SECOND_REPO)
    repository.$patch({ repoPath: SECOND_REPO, loadState: 'ready' })
    shell.navigate(CONFLICTS)
    const tabARevisionBefore = repository.tabStates[tabA]?.refreshRevision ?? -1
    const tabABefore = parkedHistory(tabA)
    const activePastBefore = shell.past.length
    const activeFutureBefore = shell.future.length
    expect(tabABefore.past).toBeGreaterThan(0)
    expect(activePastBefore).toBeGreaterThan(0)
    deferredGraph.resolve({ status: 'ok', data: graphData([]) })
    expect(await refresh).toBe(true)
    expect(repository.tabStates[tabA]?.refreshRevision).toBeGreaterThan(tabARevisionBefore)
    expect(shell.activeTabId).toBe(tabB)
    expect(parkedHistory(tabA)).toEqual(tabABefore)
    expect(shell.past.length).toBe(activePastBefore)
    expect(shell.future.length).toBe(activeFutureBefore)
  })

  it('keeps a parked tab\'s history independent from the active tab\'s after a switch (no aliasing)', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const tabA = workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate(REBASE)
    const tabAPastBeforeSwitch = shell.past.length
    expect(tabAPastBeforeSwitch).toBeGreaterThan(0)
    workspace.openRepositoryTab(SECOND_REPO)
    expect(parkedHistory(tabA).past).toBe(tabAPastBeforeSwitch)
    shell.navigate(CONFLICTS)
    shell.navigate(COMPARE)
    expect(shell.past.length).toBeGreaterThan(0)
    expect(parkedHistory(tabA).past).toBe(tabAPastBeforeSwitch)
    workspace.activateTab(tabA)
    expect(shell.past.length).toBe(tabAPastBeforeSwitch)
    expect(shell.repositorySurface).toBe('rebase')
  })

  it('discards a closed tab\'s stacks and appends nothing to the successor\'s history', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const tabA = workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate(REBASE)
    const tabB = workspace.openRepositoryTab(SECOND_REPO)
    shell.navigate(CONFLICTS)
    const successorPastBefore = shell.past.length
    const successorFutureBefore = shell.future.length
    expect(successorPastBefore).toBeGreaterThan(0)
    expect(parkedHistory(tabA).past).toBeGreaterThan(0)
    workspace.closeTab(tabA)
    expect(shell.tabStates[tabA]).toBeUndefined()
    expect(shell.activeTabId).toBe(tabB)
    expect(shell.past.length).toBe(successorPastBefore)
    expect(shell.future.length).toBe(successorFutureBefore)
  })

  it('records nothing and preserves future when navigating to the current destination', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate(REBASE)
    shell.navigate(CONFLICTS)
    shell.goBack()
    const futureBefore = shell.future.length
    const pastBefore = shell.past.length
    expect(futureBefore).toBeGreaterThan(0)
    expect(pastBefore).toBeGreaterThan(0)
    shell.navigate({ view: shell.activeView, surface: shell.repositorySurface })
    expect(shell.past.length).toBe(pastBefore)
    expect(shell.future.length).toBe(futureBefore)
  })

  it('clears future on a fresh navigation made after going back', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    workspace.openRepositoryTab(FIRST_REPO)
    shell.navigate(REBASE)
    shell.navigate(CONFLICTS)
    shell.goBack()
    expect(shell.future.length).toBeGreaterThan(0)
    shell.navigate(COMPARE)
    expect(shell.future.length).toBe(0)
  })

  it('reports no enablement and refuses to apply when no tab is active', () => {
    const shell = useShellStore()
    expect(shell.activeTabId).toBeNull()
    expect(shell.canGoBack).toBe(false)
    expect(shell.canGoForward).toBe(false)
    const viewBefore = shell.activeView
    const surfaceBefore = shell.repositorySurface
    shell.goBack()
    shell.goForward()
    expect(shell.activeView).toBe(viewBefore)
    expect(shell.repositorySurface).toBe(surfaceBefore)
    expect(shell.past.length).toBe(0)
    expect(shell.future.length).toBe(0)
  })

  it('applies a navigation with no active tab but records nothing, never lazily allocating a stack', () => {
    const shell = useShellStore()
    shell.navigate(REBASE)
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.past.length).toBe(0)
    expect(shell.future.length).toBe(0)
    expect(Object.keys(shell.tabStates)).toHaveLength(0)
  })

  it('drops the oldest entry once past exceeds the depth limit, keeping the correct survivor', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    workspace.openRepositoryTab(FIRST_REPO)
    const surfaceIds = REPOSITORY_SURFACES.map((surface) => surface.id)
    expect(surfaceIds.length).toBeGreaterThan(1)
    const entries: NavigationEntry[] = Array.from({ length: NAVIGATION_HISTORY_LIMIT + 1 }, (_, index): NavigationEntry => ({
      view: 'repository',
      surface: surfaceIds[index % surfaceIds.length],
    }))
    const firstArgument = entries[0]
    entries.forEach((entry) => shell.navigate(entry))
    expect(shell.past.length).toBe(NAVIGATION_HISTORY_LIMIT)
    expect(shell.past[0]).toEqual(firstArgument)
  })
})
