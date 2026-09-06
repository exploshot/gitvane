import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'

const SLOW_REPO = '/repos/slow'
const SECOND_REPO = '/repos/second'

beforeEach(() => { setActivePinia(createPinia()) })
afterEach(() => { vi.restoreAllMocks() })

describe('useRepositoryNavigation', () => {
  it('resumes the current repository without resetting its commit, file or tool selection', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', loadState: 'ready', selectedSha: 'commit', selectedPath: 'src/file.ts' })
    const shell = useShellStore()
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true
    const load = vi.spyOn(repository, 'loadRepository')

    await useRepositoryNavigation().openPath('/repo')

    expect(load).not.toHaveBeenCalled()
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.managingWorktrees).toBe(true)
    expect(repository.selectedSha).toBe('commit')
    expect(repository.selectedPath).toBe('src/file.ts')
  })

  it('loads a different exact path and resets repository-specific tools', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/old', loadState: 'ready' })
    const shell = useShellStore()
    shell.repositorySurface = 'conflicts'
    shell.managingWorktrees = true
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue()

    await useRepositoryNavigation().openPath('/new repo ')

    expect(load).toHaveBeenCalledTimes(1)
    const opened = useWorkspaceStore().repositoryTabFor('/new repo ')
    expect(opened).not.toBeNull()
    expect(load).toHaveBeenCalledWith('/new repo ', opened?.id)
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.managingWorktrees).toBe(false)
  })

  it('refuses a competing load of the tab that is already loading', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    let complete: () => void = () => { throw new Error('Load not started') }
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(() => {
      repository.$patch({ repoPath: SLOW_REPO, loadState: 'loading' })
      return new Promise<void>((resolve) => { complete = resolve })
    })
    const navigation = useRepositoryNavigation()

    const pending = navigation.openPath(SLOW_REPO)
    await navigation.openPath(SLOW_REPO)

    expect(workspace.tabCount).toBe(1)
    expect(load).toHaveBeenCalledTimes(1)
    complete()
    await pending
  })

  it('opens and loads a different repository while another tab is still loading', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    let complete: () => void = () => { throw new Error('Load not started') }
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation((path) => {
      if (path !== SLOW_REPO) {
        repository.$patch({ repoPath: path, loadState: 'ready' })
        return Promise.resolve()
      }
      repository.$patch({ repoPath: path, loadState: 'loading' })
      return new Promise<void>((resolve) => { complete = resolve })
    })
    const navigation = useRepositoryNavigation()

    const pending = navigation.openPath(SLOW_REPO)
    const slowTab = workspace.activeTabId
    await navigation.openPath(SECOND_REPO)
    const opened = workspace.repositoryTabFor(SECOND_REPO)

    if (slowTab === null || opened === null) throw new Error('Both repositories must own a tab')
    expect(workspace.tabCount).toBe(2)
    expect(opened.id).not.toBe(slowTab)
    expect(load).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenLastCalledWith(SECOND_REPO, opened.id)
    expect(workspace.activeTabId).toBe(opened.id)
    expect(repository.repoPath).toBe(SECOND_REPO)
    expect(shell.activeView).toBe('repository')
    expect(navigation.activateTab(slowTab)).toBe(true)
    expect(repository.repoPath).toBe(SLOW_REPO)
    complete()
    await pending
  })

  it('retries a failed current path and retains the error surface on failure', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/missing', loadState: 'error', error: { code: 'repo', message: 'Repository unavailable' } })
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue()
    await useRepositoryNavigation().openPath('/missing')
    expect(load).toHaveBeenCalledTimes(1)
    const retried = useWorkspaceStore().repositoryTabFor('/missing')
    expect(retried).not.toBeNull()
    expect(load).toHaveBeenCalledWith('/missing', retried?.id)
    expect(repository.loadState).toBe('error')
    expect(repository.error?.message).toBe('Repository unavailable')
    expect(useShellStore().activeView).toBe('repository')
  })

  it('does not redirect back when a user leaves during an outstanding load', async () => {
    const repository = useRepositoryStore()
    let complete: () => void = () => { throw new Error('Load not started') }
    vi.spyOn(repository, 'loadRepository').mockImplementation(() => new Promise<void>((resolve) => { complete = resolve }))
    const pending = useRepositoryNavigation().openPath('/repo')
    const shell = useShellStore()
    shell.setActiveView('home')
    complete()
    await pending
    expect(shell.activeView).toBe('home')
  })

  it('opens one tab per path and re-activates an open tab instead of reloading it', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
    })
    const navigation = useRepositoryNavigation()

    await navigation.openPath('/first')
    await navigation.openPath('/second')
    await navigation.openPath('/first')

    expect(workspace.tabCount).toBe(2)
    expect(workspace.tabs.length).toBeGreaterThan(1)
    expect(new Set(workspace.tabs.map((tab) => tab.repoPath)).size).toBe(workspace.tabCount)
    expect(load).toHaveBeenCalledTimes(2)
    expect(repository.repoPath).toBe('/first')
    expect(repository.activeTabId).toBe(workspace.activeTabId)
  })

  it('discards the closed tab and follows the workspace successor', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
    })
    const navigation = useRepositoryNavigation()

    await navigation.openPath('/first')
    const closing = workspace.activeTabId
    await navigation.openPath('/second')
    if (closing === null) throw new Error('The first tab must be registered')

    expect(workspace.tabCount).toBe(2)
    expect(navigation.closeTab(closing)).toBe(workspace.activeTabId)
    expect(workspace.tabCount).toBe(1)
    expect(repository.tabStates[closing]).toBeUndefined()
    expect(repository.repoPath).toBe('/second')
  })

  it('brings the repository view forward when activating a tab from another view', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
    })
    const navigation = useRepositoryNavigation()

    await navigation.openPath('/first')
    const firstTab = workspace.activeTabId
    await navigation.openPath('/second')
    if (firstTab === null) throw new Error('The first tab must be registered')
    shell.setActiveView('home')

    expect(navigation.activateTab(firstTab)).toBe(true)

    expect(repository.repoPath).toBe('/first')
    expect(shell.activeView).toBe('repository')
  })

  it('returns the shell to the home view when closing the last remaining tab', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
    })
    const navigation = useRepositoryNavigation()

    await navigation.openPath('/only')
    const only = workspace.activeTabId
    if (only === null) throw new Error('The only tab must be registered')
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true

    const successor = navigation.closeTab(only)

    expect(successor).toBeNull()
    expect(workspace.tabCount).toBe(0)
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.managingWorktrees).toBe(false)
    expect(shell.activeView).toBe('home')
  })
})
