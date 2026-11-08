import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'
const THIRD_REPO = '/Volumes/repos/store'

beforeEach(() => { setActivePinia(createPinia()) })

describe('shell tab isolation', () => {
  it('restores a tab\'s surface and worktree-manager state exactly after switching away and back', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const first = workspace.openRepositoryTab(FIRST_REPO)
    shell.repositorySurface = 'conflicts'
    shell.managingWorktrees = true
    const second = workspace.openRepositoryTab(SECOND_REPO)

    expect(shell.repositorySurface).toBe('graph')
    expect(shell.managingWorktrees).toBe(false)

    workspace.activateTab(first)

    expect(shell.repositorySurface).toBe('conflicts')
    expect(shell.managingWorktrees).toBe(true)

    workspace.activateTab(second)

    expect(shell.repositorySurface).toBe('graph')
    expect(shell.managingWorktrees).toBe(false)
  })

  it('frees a closed tab\'s shell slice without disturbing the successor\'s surface or pane state', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const first = workspace.openRepositoryTab(FIRST_REPO)
    shell.repositorySurface = 'conflicts'
    shell.managingWorktrees = false
    const second = workspace.openRepositoryTab(SECOND_REPO)
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true

    const parkedBeforeClose = Object.keys(shell.tabStates).length
    expect(parkedBeforeClose).toBe(workspace.tabCount - 1)

    const activeAfterClose = workspace.closeTab(second)

    expect(activeAfterClose).toBe(first)
    expect(shell.repositorySurface).toBe('conflicts')
    expect(shell.managingWorktrees).toBe(false)
    expect(shell.activeTabId).toBe(first)
    expect(shell.tabStates[second]).toBeUndefined()
  })

  it('leaves the active tab\'s surface and pane state untouched when closing a non-active tab, freeing only its own slice', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const first = workspace.openRepositoryTab(FIRST_REPO)
    shell.repositorySurface = 'conflicts'
    shell.managingWorktrees = true
    const second = workspace.openRepositoryTab(SECOND_REPO)
    const third = workspace.openRepositoryTab(THIRD_REPO)
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true

    const parkedBeforeClose = Object.keys(shell.tabStates).length
    expect(parkedBeforeClose).toBe(workspace.tabCount - 1)

    const activeAfterClose = workspace.closeTab(first)

    expect(activeAfterClose).toBe(third)
    expect(shell.activeTabId).toBe(third)
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.managingWorktrees).toBe(true)
    expect(shell.tabStates[first]).toBeUndefined()
    expect(shell.tabStates[second]).toBeDefined()
    expect(shell.tabStates[second]?.repositorySurface).toBe('graph')
    expect(shell.tabStates[second]?.managingWorktrees).toBe(false)
    expect(Object.keys(shell.tabStates).length).toBe(workspace.tabCount - 1)
  })

  it('returns the shell to the home view and its default surface when the last tab closes', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const navigation = useRepositoryNavigation()
    const only = workspace.openRepositoryTab(FIRST_REPO)
    shell.activeView = 'repository'
    shell.repositorySurface = 'conflicts'
    shell.managingWorktrees = true

    const successor = navigation.closeTab(only)

    expect(successor).toBeNull()
    expect(workspace.tabCount).toBe(0)
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.managingWorktrees).toBe(false)
    expect(shell.activeTabId).toBeNull()
    expect(shell.activeView).toBe('pullRequests')
  })

  it('restores a reopened tab\'s parked surface and pane state instead of resetting them', () => {
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const first = workspace.openRepositoryTab(FIRST_REPO)
    shell.repositorySurface = 'conflicts'
    shell.managingWorktrees = true
    workspace.openRepositoryTab(SECOND_REPO)
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = false

    const reopened = workspace.openRepositoryTab(FIRST_REPO)

    expect(reopened).toBe(first)
    expect(shell.activeTabId).toBe(first)
    expect(shell.repositorySurface).toBe('conflicts')
    expect(shell.managingWorktrees).toBe(true)
  })
})
