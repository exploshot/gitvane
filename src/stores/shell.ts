import { defineStore } from 'pinia'

import type { RepositorySurface } from '@/constants/repositoryView'
import type { ShellView } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import type { TabId } from '@/stores/workspace'

interface ShellTabState {
  repositorySurface: RepositorySurface
  managingWorktrees: boolean
}

interface ShellStoreState extends ShellTabState {
  activeView: ShellView
  repositoryPickerOpen: boolean
  activeTabId: TabId | null
  tabStates: Record<TabId, ShellTabState>
}

function initialTabState(): ShellTabState {
  return { repositorySurface: 'graph', managingWorktrees: false }
}

function snapshotTabState(source: ShellTabState): ShellTabState {
  return { repositorySurface: source.repositorySurface, managingWorktrees: source.managingWorktrees }
}

function applyTabState(target: ShellTabState, source: ShellTabState): void {
  Object.assign(target, snapshotTabState(source))
}

export const useShellStore = defineStore('shell', {
  state: (): ShellStoreState => ({
    activeView: 'home',
    repositoryPickerOpen: false,
    ...initialTabState(),
    activeTabId: null,
    tabStates: {},
  }),
  getters: {
    repositoryOpen(): boolean {
      return useRepositoryStore().repoPath !== null
    },
  },
  actions: {
    setActiveView(view: ShellView): void {
      this.activeView = view
    },
    registerTab(tabId: TabId): boolean {
      if (this.activeTabId === tabId || this.tabStates[tabId] !== undefined) return false
      if (this.activeTabId === null) {
        this.activeTabId = tabId
        return true
      }
      this.tabStates[tabId] = initialTabState()
      return true
    },
    activateTab(tabId: TabId): boolean {
      if (this.activeTabId === tabId) return true
      const incoming = this.tabStates[tabId]
      if (incoming === undefined) return false
      const previous = this.activeTabId
      if (previous !== null) {
        this.tabStates[previous] = snapshotTabState(this)
      }
      this.activeTabId = tabId
      applyTabState(this, incoming)
      delete this.tabStates[tabId]
      return true
    },
    discardTab(tabId: TabId): void {
      delete this.tabStates[tabId]
      if (this.activeTabId !== tabId) return
      this.activeTabId = null
      applyTabState(this, initialTabState())
    },
  },
})
