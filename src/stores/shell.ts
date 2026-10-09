import { defineStore } from 'pinia'

import { DEFAULT_REPOSITORY_SURFACE } from '@/constants/repositoryView'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REBASE_MODE_SURFACE } from '@/constants/repositoryHeader'
import type { RepositorySurface } from '@/constants/repositoryView'
import { NAVIGATION_HISTORY_LIMIT } from '@/constants/shell'
import { DEFAULT_SETTINGS_SECTION } from '@/constants/settings'
import type { SettingsSectionId } from '@/constants/settings'
import type { ShellView } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useStashStore } from '@/stores/stash'
import type { TabId } from '@/stores/workspace'
import type { AgentRunId } from '@/types/generated/bindings'

export interface NavigationEntry {
  view: ShellView
  surface: RepositorySurface
}

export type RepositoryPaletteAction = 'fetch' | 'pull' | 'push' | 'branch'

interface StashSaveDialog {
  repoPath: string
  tabId: TabId | null
  loadGeneration: number
}

interface RepositoryActionRequest {
  kind: RepositoryPaletteAction
  repoPath: string
  tabId: TabId | null
  loadGeneration: number
}

interface ShellTabState {
  repositorySurface: RepositorySurface
  managingWorktrees: boolean
  past: NavigationEntry[]
  future: NavigationEntry[]
}

interface ShellStoreState extends ShellTabState {
  settingsSection: SettingsSectionId
  activeView: ShellView
  agentRunTarget: AgentRunId | null
  navigationRevision: number
  repositoryPickerOpen: boolean
  shortcutsModalOpen: boolean
  repositoryActionRequest: RepositoryActionRequest | null
  stashSaveDialog: StashSaveDialog | null
  activeTabId: TabId | null
  tabStates: Record<TabId, ShellTabState>
}

function initialTabState(): ShellTabState {
  return { repositorySurface: DEFAULT_REPOSITORY_SURFACE, managingWorktrees: false, past: [], future: [] }
}

function snapshotTabState(source: ShellTabState): ShellTabState {
  return {
    repositorySurface: source.repositorySurface,
    managingWorktrees: source.managingWorktrees,
    past: [...source.past],
    future: [...source.future],
  }
}

function applyTabState(target: ShellTabState, source: ShellTabState): void {
  Object.assign(target, snapshotTabState(source))
}

export const useShellStore = defineStore('shell', {
  state: (): ShellStoreState => ({
    settingsSection: DEFAULT_SETTINGS_SECTION,
    activeView: 'home',
    agentRunTarget: null,
    navigationRevision: 0,
    repositoryPickerOpen: false,
    shortcutsModalOpen: false,
    repositoryActionRequest: null,
    stashSaveDialog: null,
    ...initialTabState(),
    activeTabId: null,
    tabStates: {},
  }),
  getters: {
    repositoryOpen(): boolean {
      return useRepositoryStore().repoPath !== null
    },
    canGoBack(state): boolean {
      return state.activeTabId !== null && state.past.length > 0
    },
    canGoForward(state): boolean {
      return state.activeTabId !== null && state.future.length > 0
    },
    stashSaveDialogVisible(state): boolean {
      const dialog = state.stashSaveDialog
      const repository = useRepositoryStore()
      return dialog !== null && state.activeView === 'repository'
        && state.repositorySurface === DEFAULT_REPOSITORY_SURFACE
        && repository.loadState === 'ready' && repository.repoPath === dialog.repoPath
        && repository.activeTabId === dialog.tabId && repository.loadGeneration === dialog.loadGeneration
        && (repository.error === null || !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.error.code))
        && (repository.refreshState !== 'error' || repository.refreshError === null
          || !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code))
    },
  },
  actions: {
    openStashSave(): boolean {
      const repository = useRepositoryStore()
      const path = repository.repoPath
      if (path === null || repository.loadState !== 'ready' || this.repositorySurface === REBASE_MODE_SURFACE
        || repository.error !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.error.code)
        || repository.refreshState === 'error' && repository.refreshError !== null
          && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code)
        || useStashStore().stateFor(path).savePending) return false
      this.navigate({ view: 'repository', surface: DEFAULT_REPOSITORY_SURFACE })
      this.stashSaveDialog = { repoPath: path, tabId: repository.activeTabId, loadGeneration: repository.loadGeneration }
      return true
    },
    closeStashSave(): void {
      this.stashSaveDialog = null
    },
    requestRepositoryAction(kind: RepositoryPaletteAction): boolean {
      const repository = useRepositoryStore()
      const path = repository.repoPath
      if (path === null || repository.loadState !== 'ready' || this.repositorySurface === REBASE_MODE_SURFACE
        || repository.error !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.error.code)
        || repository.refreshState === 'error' && repository.refreshError !== null
          && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code)) return false
      this.navigate({ view: 'repository', surface: this.repositorySurface })
      this.repositoryActionRequest = {
        kind, repoPath: path, tabId: repository.activeTabId, loadGeneration: repository.loadGeneration,
      }
      return true
    },
    consumeRepositoryAction(kind: RepositoryPaletteAction): boolean {
      const request = this.repositoryActionRequest
      if (request === null || request.kind !== kind) return false
      this.repositoryActionRequest = null
      const repository = useRepositoryStore()
      return repository.loadState === 'ready' && repository.repoPath === request.repoPath
        && repository.activeTabId === request.tabId && repository.loadGeneration === request.loadGeneration
    },
    setRepositorySurface(tabId: TabId, surface: RepositorySurface): boolean {
      if (this.activeTabId === tabId) {
        if (this.repositorySurface !== surface) {
          this.navigationRevision += 1
          this.repositoryActionRequest = null
          this.stashSaveDialog = null
        }
        this.repositorySurface = surface
        return true
      }
      const tabState = this.tabStates[tabId]
      if (tabState === undefined) return false
      tabState.repositorySurface = surface
      return true
    },
    registerTab(tabId: TabId): boolean {
      if (this.activeTabId === tabId || this.tabStates[tabId] !== undefined) return false
      if (this.activeTabId === null) {
        this.activeTabId = tabId
        this.navigationRevision += 1
        return true
      }
      this.tabStates[tabId] = initialTabState()
      return true
    },
    activateTab(tabId: TabId): boolean {
      if (this.activeTabId === tabId) return true
      const incoming = this.tabStates[tabId]
      if (incoming === undefined) return false
      this.repositoryActionRequest = null
      this.stashSaveDialog = null
      const previous = this.activeTabId
      if (previous !== null) {
        this.tabStates[previous] = snapshotTabState(this)
      }
      this.activeTabId = tabId
      this.navigationRevision += 1
      applyTabState(this, incoming)
      delete this.tabStates[tabId]
      return true
    },
    discardTab(tabId: TabId): void {
      delete this.tabStates[tabId]
      if (this.activeTabId !== tabId) return
      this.repositoryActionRequest = null
      this.stashSaveDialog = null
      this.activeTabId = null
      this.navigationRevision += 1
      applyTabState(this, initialTabState())
    },
    navigate(entry: NavigationEntry): void {
      const previous: NavigationEntry = { view: this.activeView, surface: this.repositorySurface }
      const changed = previous.view !== entry.view || previous.surface !== entry.surface
      if (changed) {
        this.repositoryActionRequest = null
        this.stashSaveDialog = null
      }
      this.activeView = entry.view
      this.repositorySurface = entry.surface
      this.navigationRevision += 1
      if (this.activeTabId === null || !changed) return
      this.past.push(previous)
      if (this.past.length > NAVIGATION_HISTORY_LIMIT) this.past.shift()
      this.future = []
    },
    openAgentRun(runId: AgentRunId): void {
      this.agentRunTarget = runId
      this.navigate({ view: 'agents', surface: this.repositorySurface })
    },
    openSettings(section?: SettingsSectionId): void {
      this.settingsSection = section ?? this.settingsSection
      if (this.activeView === 'settings') return
      this.navigate({ view: 'settings', surface: this.repositorySurface })
    },
    closeSettings(): void {
      if (this.activeView !== 'settings') return
      if (this.canGoBack) {
        this.goBack()
        return
      }
      this.navigate({ view: this.repositoryOpen ? 'repository' : 'home', surface: this.repositorySurface })
    },
    goBack(): void {
      if (!this.canGoBack) return
      const current: NavigationEntry = { view: this.activeView, surface: this.repositorySurface }
      const previous = this.past.pop()
      if (previous === undefined) return
      this.repositoryActionRequest = null
      this.stashSaveDialog = null
      this.future.push(current)
      this.activeView = previous.view
      this.repositorySurface = previous.surface
      this.navigationRevision += 1
    },
    goForward(): void {
      if (!this.canGoForward) return
      const current: NavigationEntry = { view: this.activeView, surface: this.repositorySurface }
      const next = this.future.pop()
      if (next === undefined) return
      this.repositoryActionRequest = null
      this.stashSaveDialog = null
      this.past.push(current)
      if (this.past.length > NAVIGATION_HISTORY_LIMIT) this.past.shift()
      this.activeView = next.view
      this.repositorySurface = next.surface
      this.navigationRevision += 1
    },
  },
})
