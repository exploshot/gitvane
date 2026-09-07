import { defineStore } from 'pinia'
import { markRaw } from 'vue'

import { canonicalRepositoryPath, repositoryTabLabel } from '@/composables/useRepositoryPath'
import { EXPLORER_SCROLL_START } from '@/constants/explorer'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import {
  FIRST_TAB_SEQUENCE,
  NO_TAB_INDEX,
  PREVIOUS_TAB_OFFSET,
  REPOSITORY_TAB_KIND,
  SINGLE_TAB_REMOVAL,
  TAB_SEQUENCE_STEP,
  WORKSPACE_TAB_ID_PREFIX,
} from '@/constants/workspace'
import type { WorkingComparison } from '@/constants/repositoryWorkbench'
import { useConflictStore } from '@/stores/conflict'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import type { DiffFile, DiffFileSummary, IpcError } from '@/types/generated/bindings'

export type TabId = string

// NGG-151: tab-scoped view state, keyed off the tab identity, not held
// on the single mounted GcRepositoryView instance or its composables.
export interface WorktreeInspectionViewRecord {
  path: string | null
  comparison: WorkingComparison
  selectedPath: string | null
  entries: DiffFileSummary[]
  files: DiffFile[]
  error: IpcError | null
  pending: boolean
}

export interface RepositoryTabViewRecord {
  surface: 'history' | 'changes'
  search: string
  graphReveal: GraphRevealTarget | null
  workingPath: string | null
  workingRowKey: string | null
  diffClosed: boolean
  explorerWidth: number
  inspectorWidth: number
  diffHeight: number
  explorerQuery: string
  graphScrollTop: number
  diffScrollTop: number
  diffScrollLeft: number
  explorerCollapsed: boolean
  inspectorCollapsed: boolean
  focused: boolean
}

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
  inspectionViews: Record<TabId, WorktreeInspectionViewRecord>
  repositoryViews: Record<TabId, RepositoryTabViewRecord>
  parentTabs: Record<TabId, TabId>
  explorerScrolls: Record<TabId, number>
}

export const useWorkspaceStore = defineStore('workspace', {
  state: (): WorkspaceStoreState => ({
    tabs: [],
    activeTabId: null,
    sequence: FIRST_TAB_SEQUENCE,
    inspectionViews: {},
    repositoryViews: {},
    parentTabs: {},
    explorerScrolls: {},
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
    // see NGG-208: a child tab owns its own link back to the tab that opened it.
    linkParentTab(id: TabId, parentId: TabId): boolean {
      if (id === parentId || this.tabFor(id) === null || this.tabFor(parentId) === null) return false
      for (let ancestor: TabId | undefined = parentId; ancestor !== undefined; ancestor = this.parentTabs[ancestor]) {
        if (ancestor === id) return false
      }
      this.parentTabs[id] = parentId
      return true
    },
    parentTabFor(id: TabId): WorkspaceTab | null {
      const parentId = this.parentTabs[id]
      return parentId === undefined ? null : this.tabFor(parentId)
    },
    explorerScrollFor(id: TabId): number {
      return this.explorerScrolls[id] ?? EXPLORER_SCROLL_START
    },
    rememberExplorerScroll(id: TabId, offset: number): boolean {
      if (this.tabFor(id) === null || !Number.isFinite(offset) || offset < EXPLORER_SCROLL_START) return false
      this.explorerScrolls[id] = offset
      return true
    },
    // see NGG-136 unit 6
    setTabAvailability(id: TabId, available: boolean): boolean {
      const tab = this.tabFor(id)
      if (tab === null) return false
      tab.available = available
      return true
    },
    inspectionViewFor(id: TabId): WorktreeInspectionViewRecord | null {
      return this.inspectionViews[id] ?? null
    },
    setInspectionView(id: TabId, view: WorktreeInspectionViewRecord): void {
      if (this.tabFor(id) === null) return
      this.inspectionViews[id] = { ...view, entries: markRaw(view.entries), files: markRaw(view.files) }
    },
    repositoryViewFor(id: TabId): RepositoryTabViewRecord | null {
      return this.repositoryViews[id] ?? null
    },
    setRepositoryView(id: TabId, view: RepositoryTabViewRecord): void {
      if (this.tabFor(id) === null) return
      this.repositoryViews[id] = view
    },
    closeTab(id: TabId): TabId | null {
      const index = this.tabs.findIndex((tab) => tab.id === id)
      if (index === NO_TAB_INDEX) return this.activeTabId
      const closingActive = this.activeTabId === id
      this.tabs.splice(index, SINGLE_TAB_REMOVAL)
      delete this.inspectionViews[id]
      delete this.repositoryViews[id]
      delete this.parentTabs[id]
      delete this.explorerScrolls[id]
      for (const [child, parent] of Object.entries(this.parentTabs)) {
        if (parent === id) delete this.parentTabs[child]
      }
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
