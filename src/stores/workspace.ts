import { defineStore } from 'pinia'
import { markRaw } from 'vue'

import { canonicalRepositoryPath, repositoryTabLabel } from '@/composables/useRepositoryPath'
import { isExplorerExpansionKey, normalizeExplorerExpansions } from '@/composables/explorerExpansion'
import { EXPLORER_SCROLL_START } from '@/constants/explorer'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import {
  COMMIT_DRAFT_INITIAL_SEQUENCE,
  COMMIT_DRAFT_REVISION_STEP,
  FIRST_TAB_SEQUENCE,
  NO_TAB_INDEX,
  PREVIOUS_TAB_OFFSET,
  REPOSITORY_TAB_KIND,
  REVIEW_TAB_KIND,
  SINGLE_TAB_REMOVAL,
  TAB_MOVE_INDEX_OFFSET,
  TAB_MOVE_INSERT_DELETE_COUNT,
  TAB_MOVE_MIN_INDEX,
  TAB_SEQUENCE_STEP,
  WORKSPACE_TAB_ID_PREFIX,
} from '@/constants/workspace'
import type { WorkingComparison } from '@/constants/repositoryWorkbench'
import { useConflictStore } from '@/stores/conflict'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import type { LocalPullRequestIdentity } from '@/stores/localPullRequests'
import { useShellStore } from '@/stores/shell'
import { useMessagesStore } from '@/stores/messages'
import { VIEW_STATE_COPY } from '@/constants/worktreeViewPersistence'
import { TOAST_COPY, useToastStore } from '@/stores/toasts'
import { useStashStore } from '@/stores/stash'
import type { DiffFile, DiffFileSummary, IpcError, WorkspaceReview } from '@/types/generated/bindings'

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
  graphScrollAnchor: { sha: string; offset: number } | null
  diffScrollTop: number
  diffScrollLeft: number
  explorerCollapsed: boolean
  inspectorCollapsed: boolean
  focused: boolean
}

// NGG-136: runtime-only commit draft, one record per tab, never persisted.
export interface CommitAuthorOverride {
  name: string
  email: string
}

export interface CommitDraftRecord {
  repoPath: string
  summary: string
  description: string
  amend: boolean
  amendHeadSha: string | null
  amendStale: boolean
  authorOverride: CommitAuthorOverride | null
  revision: number
}

export type CommitDraftInput = Omit<CommitDraftRecord, 'revision'>

export interface RepositoryWorkspaceTab {
  id: TabId
  kind: typeof REPOSITORY_TAB_KIND
  repoPath: string
  recentPath?: string | null
  label: string
  available: boolean
}

export interface ProviderReviewWorkspaceTab {
  id: TabId
  kind: typeof REVIEW_TAB_KIND
  reviewSource: 'provider'
  repoPath: null
  review: WorkspaceReview
  localReview: null
  label: string
  available: boolean
}

export interface LocalReviewWorkspaceTab {
  id: TabId
  kind: typeof REVIEW_TAB_KIND
  reviewSource: 'local'
  repoPath: string
  review: null
  localReview: LocalPullRequestIdentity
  label: string
  available: boolean
}

export type ReviewWorkspaceTab = ProviderReviewWorkspaceTab | LocalReviewWorkspaceTab
export type WorkspaceTab = RepositoryWorkspaceTab | ReviewWorkspaceTab

export interface CommitRevealRequest {
  tabId: TabId | null
  repoPath: string
  sha: string
  loadGeneration: number
}

interface WorkspaceStoreState {
  tabs: WorkspaceTab[]
  commitRevealRequest: CommitRevealRequest | null
  activeTabId: TabId | null
  sequence: number
  inspectionViews: Record<TabId, WorktreeInspectionViewRecord>
  repositoryViews: Record<TabId, RepositoryTabViewRecord>
  parentTabs: Record<TabId, TabId>
  explorerScrolls: Record<TabId, number>
  explorerExpansions: Record<TabId, Record<string, boolean>>
  commitDrafts: Record<TabId, CommitDraftRecord>
  // NGG-136: never reused, so a deleted and recreated draft cannot inherit a
  // revision an in-flight commit still holds.
  commitDraftSequence: number
}

// see NGG-136: exact strings, so whitespace a user typed survives; submission
// separately requires a non-empty trimmed summary.
function emptyCommitDraft(draft: CommitDraftInput): boolean {
  return draft.summary.length === 0 && draft.description.length === 0
    && !draft.amend && draft.authorOverride === null
}

function sameCommitDraft(record: CommitDraftRecord, draft: CommitDraftInput): boolean {
  return record.repoPath === draft.repoPath && record.summary === draft.summary
    && record.description === draft.description && record.amend === draft.amend
    && record.amendHeadSha === draft.amendHeadSha && record.amendStale === draft.amendStale
    && record.authorOverride?.name === draft.authorOverride?.name
    && record.authorOverride?.email === draft.authorOverride?.email
}

export const useWorkspaceStore = defineStore('workspace', {
  state: (): WorkspaceStoreState => ({
    tabs: [],
    commitRevealRequest: null,
    activeTabId: null,
    sequence: FIRST_TAB_SEQUENCE,
    inspectionViews: {},
    repositoryViews: {},
    parentTabs: {},
    explorerScrolls: {},
    explorerExpansions: {},
    commitDrafts: {},
    commitDraftSequence: COMMIT_DRAFT_INITIAL_SEQUENCE,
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
    settleViewPersistenceFailure(key: string, path: string | null, message: string, retry: () => Promise<void>): void {
      const action = { label: VIEW_STATE_COPY.retry, run: retry }
      useMessagesStore().add({ key, severity: 'error', source: VIEW_STATE_COPY.retry, text: message, action,
        identity: { kind: 'workspace-restore', subject: path ?? key } }, { toast: false })
      useToastStore().show({ key, kind: 'error', message, action, journaled: true })
    },
    completeViewPersistenceRetry(key: string): void {
      useToastStore().show({ key, kind: 'success', message: TOAST_COPY.recovered })
    },
    settleViewPersistenceNotice(key: string, message: string): void {
      useToastStore().show({ key, kind: 'warning', message })
    },
    rebindRemoteEndpoint(previous: string, next: string): TabId[] {
      if (this.tabs.some(tab => tab.kind === REPOSITORY_TAB_KIND && tab.repoPath === next)) return []
      const rebound: TabId[] = []
      for (const tab of this.tabs) {
        if (tab.kind !== REPOSITORY_TAB_KIND || tab.repoPath !== previous) continue
        tab.repoPath = next
        tab.label = repositoryTabLabel(next)
        const draft = this.commitDrafts[tab.id]
        if (draft?.repoPath === previous) draft.repoPath = next
        rebound.push(tab.id)
      }
      if (this.commitRevealRequest?.repoPath === previous) this.commitRevealRequest.repoPath = next
      return rebound
    },
    tabFor(id: TabId): WorkspaceTab | null {
      return this.tabs.find((tab) => tab.id === id) ?? null
    },
    repositoryTabFor(repoPath: string): WorkspaceTab | null {
      const canonical = canonicalRepositoryPath(repoPath)
      return this.tabs.find((tab) => tab.kind === REPOSITORY_TAB_KIND && tab.repoPath === canonical) ?? null
    },
    setRepositoryTabRecentPath(id: TabId, recentPath: string): void {
      const tab = this.tabFor(id)
      if (tab?.kind === REPOSITORY_TAB_KIND) tab.recentPath = recentPath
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
        recentPath: null,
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
    openReviewTab(review: WorkspaceReview, label: string): TabId {
      const existing = this.tabs.find(tab => tab.kind === REVIEW_TAB_KIND
        && tab.reviewSource === 'provider'
        && tab.review.connectionId === review.connectionId && tab.review.remoteId === review.remoteId
        && tab.review.number === review.number)
      if (existing) { this.activateTab(existing.id); return existing.id }
      const id = `${WORKSPACE_TAB_ID_PREFIX}${this.sequence}`
      this.sequence += TAB_SEQUENCE_STEP
      useReviewTabsStore().register(id, review)
      useReviewDraftsStore().register(id, review)
      useShellStore().registerTab(id)
      this.tabs.push({ id, kind: REVIEW_TAB_KIND, reviewSource: 'provider', repoPath: null,
        review: { ...review }, localReview: null, label, available: true })
      this.activateTab(id)
      return id
    },
    openLocalReviewTab(identity: LocalPullRequestIdentity, label: string): TabId {
      const localIdentity = { ...identity, repoPath: canonicalRepositoryPath(identity.repoPath) }
      const existing = this.tabs.find(tab => tab.kind === REVIEW_TAB_KIND
        && tab.reviewSource === 'local' && tab.localReview.repoPath === localIdentity.repoPath
        && tab.localReview.localPullRequestId === localIdentity.localPullRequestId)
      if (existing) { this.activateTab(existing.id); return existing.id }
      const id = `${WORKSPACE_TAB_ID_PREFIX}${this.sequence}`
      this.sequence += TAB_SEQUENCE_STEP
      useLocalPullRequestsStore().registerReview(id, localIdentity)
      useShellStore().registerTab(id)
      this.tabs.push({ id, kind: REVIEW_TAB_KIND, reviewSource: 'local', repoPath: localIdentity.repoPath,
        review: null, localReview: localIdentity, label, available: true })
      this.activateTab(id)
      return id
    },
    activateTab(id: TabId): boolean {
      const tab = this.tabFor(id)
      if (tab === null) return false
      if (tab.kind === REPOSITORY_TAB_KIND) {
        if (!useRepositoryStore().activateTab(id)) return false
        useConflictStore().activateTab(id)
        useRebaseStore().activateTab(id)
      }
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
    explorerExpansionFor(id: TabId): Readonly<Record<string, boolean>> {
      return this.explorerExpansions[id] ?? {}
    },
    setExplorerExpansion(id: TabId, key: string, expanded: boolean): boolean {
      if (this.tabFor(id) === null) return false
      if (!isExplorerExpansionKey(key)) return false
      const expansions = Object.fromEntries([
        ...Object.entries(this.explorerExpansions[id] ?? {}).filter(([existingKey]) => existingKey !== key),
        [key, expanded],
      ])
      const normalized = normalizeExplorerExpansions(expansions, key)
      if (!Object.prototype.hasOwnProperty.call(normalized, key)) return false
      this.explorerExpansions[id] = normalized
      return true
    },
    restoreExplorerExpansions(id: TabId, expansions: Record<string, boolean>): boolean {
      if (this.tabFor(id) === null) return false
      this.explorerExpansions[id] = normalizeExplorerExpansions(expansions)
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
    commitDraftOwner(key: TabId, repoPath: string): boolean {
      const tab = this.tabFor(key)
      return tab !== null && tab.repoPath === repoPath
    },
    // see NGG-136: drafts survive refresh, tab switching and remount; only an
    // exact live-tab, path and revision match may drop one.
    commitDraftFor(key: TabId, repoPath: string): CommitDraftRecord | null {
      const record = this.commitDrafts[key]
      if (record === undefined || record.repoPath !== repoPath) return null
      return this.commitDraftOwner(key, repoPath) ? record : null
    },
    setCommitDraft(key: TabId, draft: CommitDraftInput): number | null {
      if (!this.commitDraftOwner(key, draft.repoPath)) return null
      if (emptyCommitDraft(draft)) {
        delete this.commitDrafts[key]
        return null
      }
      const previous = this.commitDrafts[key]
      if (previous !== undefined && sameCommitDraft(previous, draft)) return previous.revision
      this.commitDraftSequence += COMMIT_DRAFT_REVISION_STEP
      this.commitDrafts[key] = { ...draft, revision: this.commitDraftSequence }
      return this.commitDraftSequence
    },
    clearCommitDraft(key: TabId, repoPath: string, revision: number): boolean {
      const record = this.commitDrafts[key]
      if (record === undefined || record.repoPath !== repoPath || record.revision !== revision) return false
      delete this.commitDrafts[key]
      return true
    },
    // see NGG-136: bounds-clamped reorder; persists via the same tabs
    // array the session watcher already snapshots in order.
    moveTab(id: TabId, toIndex: number): boolean {
      const fromIndex = this.tabs.findIndex((tab) => tab.id === id)
      if (fromIndex === NO_TAB_INDEX) return false
      const clampedIndex = Math.min(Math.max(toIndex, TAB_MOVE_MIN_INDEX), this.tabs.length - TAB_MOVE_INDEX_OFFSET)
      if (clampedIndex === fromIndex) return true
      const [moved] = this.tabs.splice(fromIndex, SINGLE_TAB_REMOVAL)
      if (moved === undefined) return false
      this.tabs.splice(clampedIndex, TAB_MOVE_INSERT_DELETE_COUNT, moved)
      return true
    },
    closeTab(id: TabId): TabId | null {
      const index = this.tabs.findIndex((tab) => tab.id === id)
      if (index === NO_TAB_INDEX) return this.activeTabId
      const drafts = useReviewDraftsStore()
      const draftRecord = drafts.records[id]
      if (draftRecord !== undefined && draftRecord.draft !== null
        && (drafts.timers[id] !== undefined || draftRecord.syncState !== 'saved')) {
        void drafts.close(id).then(() => {
          if (drafts.records[id] === undefined && this.tabs.some(tab => tab.id === id)) this.closeTab(id)
        })
        return this.activeTabId
      }
      const closingActive = this.activeTabId === id
      const repository = useRepositoryStore()
      const closingRepoPath = repository.resolveTab(id)?.state.repoPath
      const closingTab = this.tabs[index]
      this.tabs.splice(index, SINGLE_TAB_REMOVAL)
      if (closingTab?.kind === REPOSITORY_TAB_KIND) useStashStore().evict(closingTab.repoPath)
      delete this.inspectionViews[id]
      delete this.repositoryViews[id]
      if (this.commitRevealRequest?.tabId === id) this.commitRevealRequest = null
      delete this.parentTabs[id]
      delete this.explorerScrolls[id]
      delete this.explorerExpansions[id]
      delete this.commitDrafts[id]
      useReviewTabsStore().close(id)
      const localPullRequests = useLocalPullRequestsStore()
      localPullRequests.closeReview(id)
      if (closingRepoPath !== undefined && localPullRequests.repoPath === closingRepoPath) {
        localPullRequests.clearRepository()
      }
      void drafts.close(id)
      for (const [child, parent] of Object.entries(this.parentTabs)) {
        if (parent === id) delete this.parentTabs[child]
      }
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
      this.activateTab(successor.id)
      return this.activeTabId
    },
  },
})
