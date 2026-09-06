import { defineStore } from 'pinia'

import { canonicalRepositoryPath, repositoryTabLabel } from '@/composables/useRepositoryPath'
import {
  FIRST_TAB_SEQUENCE,
  NO_TAB_INDEX,
  PREVIOUS_TAB_OFFSET,
  REPOSITORY_TAB_KIND,
  SINGLE_TAB_REMOVAL,
  TAB_SEQUENCE_STEP,
  WORKSPACE_TAB_ID_PREFIX,
} from '@/constants/workspace'
import { useConflictStore } from '@/stores/conflict'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

export type TabId = string

export interface RepositoryWorkspaceTab {
  id: TabId
  kind: typeof REPOSITORY_TAB_KIND
  repoPath: string
  label: string
  available: boolean
}

export type WorkspaceTab = RepositoryWorkspaceTab

interface WorkspaceStoreState {
  tabs: WorkspaceTab[]
  activeTabId: TabId | null
  sequence: number
}

export const useWorkspaceStore = defineStore('workspace', {
  state: (): WorkspaceStoreState => ({
    tabs: [],
    activeTabId: null,
    sequence: FIRST_TAB_SEQUENCE,
  }),
  getters: {
    activeTab(state): WorkspaceTab | null {
      return state.tabs.find((tab) => tab.id === state.activeTabId) ?? null
    },
    tabCount(state): number {
      return state.tabs.length
    },
  },
  actions: {
    tabFor(id: TabId): WorkspaceTab | null {
      return this.tabs.find((tab) => tab.id === id) ?? null
    },
    repositoryTabFor(repoPath: string): WorkspaceTab | null {
      const canonical = canonicalRepositoryPath(repoPath)
      return this.tabs.find((tab) => tab.kind === REPOSITORY_TAB_KIND && tab.repoPath === canonical) ?? null
    },
    openRepositoryTab(repoPath: string): TabId {
      const canonical = canonicalRepositoryPath(repoPath)
      const existing = this.repositoryTabFor(canonical)
      if (existing !== null) {
        this.activateTab(existing.id)
        return existing.id
      }
      const id = `${WORKSPACE_TAB_ID_PREFIX}${this.sequence}`
      this.sequence += TAB_SEQUENCE_STEP
      const repository = useRepositoryStore()
      const conflict = useConflictStore()
      const rebase = useRebaseStore()
      const shell = useShellStore()
      repository.registerTab(id)
      conflict.registerTab(id)
      rebase.registerTab(id)
      shell.registerTab(id)
      this.tabs.push({
        id,
        kind: REPOSITORY_TAB_KIND,
        repoPath: canonical,
        label: repositoryTabLabel(canonical),
        available: true,
      })
      this.activeTabId = id
      repository.activateTab(id)
      conflict.activateTab(id)
      rebase.activateTab(id)
      shell.activateTab(id)
      return id
    },
    activateTab(id: TabId): boolean {
      if (this.tabFor(id) === null) return false
      if (!useRepositoryStore().activateTab(id)) return false
      useConflictStore().activateTab(id)
      useRebaseStore().activateTab(id)
      useShellStore().activateTab(id)
      this.activeTabId = id
      return true
    },
    // see NGG-136 unit 6
    setTabAvailability(id: TabId, available: boolean): boolean {
      const tab = this.tabFor(id)
      if (tab === null) return false
      tab.available = available
      return true
    },
    closeTab(id: TabId): TabId | null {
      const index = this.tabs.findIndex((tab) => tab.id === id)
      if (index === NO_TAB_INDEX) return this.activeTabId
      const closingActive = this.activeTabId === id
      this.tabs.splice(index, SINGLE_TAB_REMOVAL)
      const repository = useRepositoryStore()
      const conflict = useConflictStore()
      const rebase = useRebaseStore()
      const shell = useShellStore()
      repository.discardTab(id)
      conflict.discardTab(id)
      rebase.discardTab(id)
      shell.discardTab(id)
      if (!closingActive) return this.activeTabId
      const successor = this.tabs[index] ?? this.tabs[index - PREVIOUS_TAB_OFFSET] ?? null
      if (successor === null) {
        this.activeTabId = null
        return null
      }
      this.activeTabId = successor.id
      repository.activateTab(successor.id)
      conflict.activateTab(successor.id)
      rebase.activateTab(successor.id)
      shell.activateTab(successor.id)
      return this.activeTabId
    },
  },
})
