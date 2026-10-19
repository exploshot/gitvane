import { defineStore } from 'pinia'

import {
  deleteSavedPrView,
  listSavedPrViews,
  previewSavedPrViewMatches,
  reorderSavedPrViews,
  upsertSavedPrView,
} from '@/api/savedPrViews'
import {
  mergeSavedPrViewEntries,
  moveSavedPrViewId,
  savedPrViewOrderedIds,
} from '@/composables/savedPrViewOrder'
import type { SavedPrViewEntry } from '@/composables/savedPrViewOrder'
import { SAVED_PR_VIEW_COPY, SAVED_PR_VIEW_COUNT_BUDGET } from '@/constants/savedPrViews'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { savedPrViewPredicateLabel, savedPrViewRejectedToDraft } from '@/composables/savedPrViewFilter'
import type {
  PrQuery,
  SavedPrViewDto,
  SavedPrViewInput,
  SavedPrViewMatchPreview,
  SavedPrViewRejectionDto,
} from '@/types/generated/bindings'
import { savedPrViewErrorMessage } from '@/utils/savedPrViewError'

export type SavedPrViewLoadState = 'idle' | 'loading' | 'ready' | 'error'

export interface SavedPrViewsState {
  providerAccountId: string | null
  views: SavedPrViewDto[]
  rejected: SavedPrViewRejectionDto[]
  limit: number
  truncated: boolean
  loadState: SavedPrViewLoadState
  loadError: string | null
  countError: string | null
  selectedViewId: string | null
  matchCounts: Record<string, SavedPrViewMatchPreview>
  mutationPending: boolean
  generation: number
  loadGeneration: number
  countGeneration: number
}

const SAVED_VIEW_LOAD_TOAST_KEY = 'saved-pr-view-load-error'
const SAVED_VIEW_COUNT_TOAST_KEY = 'saved-pr-view-count-error'
const SAVED_VIEW_MUTATION_TOAST_KEY = 'saved-pr-view-mutation-error'

export const useSavedPrViewsStore = defineStore('savedPrViews', {
  state: (): SavedPrViewsState => ({
    providerAccountId: null,
    views: [],
    rejected: [],
    limit: 0,
    truncated: false,
    loadState: 'idle',
    loadError: null,
    countError: null,
    selectedViewId: null,
    matchCounts: {},
    mutationPending: false,
    generation: 0,
    loadGeneration: 0,
    countGeneration: 0,
  }),
  getters: {
    entries(state): SavedPrViewEntry[] {
      return mergeSavedPrViewEntries(state.views, state.rejected)
    },
    orderedIds(): string[] {
      return savedPrViewOrderedIds(this.entries)
    },
    selectedEntry(state): SavedPrViewEntry | null {
      const id = state.selectedViewId
      if (id === null) return null
      return this.entries.find(entry => entry.id === id) ?? null
    },
    // see NGG-324
    reorderable(state): boolean {
      return state.providerAccountId !== null && !state.truncated && this.entries.length > 1
    },
    countsTruncated(state): boolean {
      return state.views.length > SAVED_PR_VIEW_COUNT_BUDGET
    },
    nextSortOrder(): number {
      const orders = this.entries.map(entry => entry.sortOrder)
      return orders.length === 0 ? 0 : Math.max(...orders) + 1
    },
  },
  actions: {
    setAccount(providerAccountId: string | null): void {
      if (this.providerAccountId === providerAccountId) return
      usePullRequestDashboardStore().clearSavedView()
      this.generation++
      this.providerAccountId = providerAccountId
      this.views = []
      this.rejected = []
      this.limit = 0
      this.truncated = false
      this.matchCounts = {}
      this.loadError = null
      this.countError = null
      this.mutationPending = false
      this.loadState = 'idle'
      if (providerAccountId !== null) void this.load()
    },
    async load(): Promise<boolean> {
      const accountId = this.providerAccountId
      if (accountId === null) return false
      const generation = this.generation
      const loadGeneration = ++this.loadGeneration
      this.loadState = 'loading'
      this.loadError = null
      try {
        const page = await listSavedPrViews(accountId)
        if (generation !== this.generation || loadGeneration !== this.loadGeneration) return false
        const previousRejected = this.rejected
        this.views = page.views
        this.rejected = page.rejected
        this.limit = page.limit
        this.truncated = page.truncated
        if (page.truncated) useMessagesStore().add({ key: `saved-pr-view:${accountId}:truncated`,
          identity: { kind: 'saved-pr-view', subject: `${accountId}:truncated` },
          severity: 'warning', source: SAVED_PR_VIEW_COPY.listLabel,
          text: SAVED_PR_VIEW_COPY.truncated(page.limit) })
        else useMessagesStore().dismissIdentity({ kind: 'saved-pr-view', subject: `${accountId}:truncated` })
        if (page.views.length > SAVED_PR_VIEW_COUNT_BUDGET) useMessagesStore().add({ key: `saved-pr-view:${accountId}:count-budget`,
          identity: { kind: 'saved-pr-view', subject: `${accountId}:count-budget` },
          severity: 'warning', source: SAVED_PR_VIEW_COPY.listLabel,
          text: SAVED_PR_VIEW_COPY.countsTruncated(SAVED_PR_VIEW_COUNT_BUDGET) })
        else useMessagesStore().dismissIdentity({ kind: 'saved-pr-view', subject: `${accountId}:count-budget` })
        for (const rejected of page.rejected) {
          const reason = rejected.reason
          const predicate = savedPrViewPredicateLabel(reason) ?? SAVED_PR_VIEW_COPY.unknownPredicate
          useMessagesStore().add({ key: `saved-pr-view:${accountId}:${rejected.id}`,
            identity: { kind: 'saved-pr-view', subject: `${accountId}:${rejected.id}` },
            severity: 'warning', source: SAVED_PR_VIEW_COPY.listLabel,
            text: reason.kind === 'undecodable' ? SAVED_PR_VIEW_COPY.undecodable : SAVED_PR_VIEW_COPY.invalidFilterDetail(predicate),
            detail: rejected.name })
        }
        const rejectedIds = new Set(page.rejected.map(rejected => rejected.id))
        for (const rejected of previousRejected) {
          if (!rejectedIds.has(rejected.id)) useMessagesStore().dismissIdentity({ kind: 'saved-pr-view', subject: `${accountId}:${rejected.id}` })
        }
        this.matchCounts = {}
        this.countError = null
        this.loadState = 'ready'
        useMessagesStore().dismissKey(JSON.stringify([SAVED_VIEW_LOAD_TOAST_KEY, accountId]))
        const selected = this.selectedEntry
        if (this.selectedViewId !== null && selected?.kind !== 'evaluable') {
          usePullRequestDashboardStore().clearSavedView(true)
        } else if (selected?.kind === 'evaluable') {
          const dashboard = usePullRequestDashboardStore()
          const active = dashboard.activeView
          if (active === null || active.accountId !== accountId
            || JSON.stringify(active.filter) !== JSON.stringify(selected.view.filter)) {
            dashboard.setSavedView(accountId, selected.view.filter, selected.id)
          }
        }
      } catch (reason: unknown) {
        if (generation !== this.generation || loadGeneration !== this.loadGeneration) return false
        this.loadState = 'error'
        this.loadError = savedPrViewErrorMessage(reason, SAVED_PR_VIEW_COPY.operationFailed)
        useToastStore().show({ key: JSON.stringify([SAVED_VIEW_LOAD_TOAST_KEY, accountId]), kind: 'error', message: this.loadError })
        return false
      }
      await this.refreshMatchCounts()
      return generation === this.generation && loadGeneration === this.loadGeneration && this.loadState === 'ready'
    },
    async refreshMatchCounts(): Promise<void> {
      const accountId = this.providerAccountId
      if (accountId === null) return
      const generation = this.generation
      const loadGeneration = this.loadGeneration
      const countGeneration = ++this.countGeneration
      const counted: Record<string, SavedPrViewMatchPreview> = {}
      let failed = false
      this.countError = null
      for (const view of this.views.slice(0, SAVED_PR_VIEW_COUNT_BUDGET)) {
        let preview: SavedPrViewMatchPreview | null = null
        try {
          preview = await this.previewMatches(view.filter)
        } catch (reason: unknown) {
          if (generation === this.generation && loadGeneration === this.loadGeneration && countGeneration === this.countGeneration) {
            this.countError = savedPrViewErrorMessage(reason, SAVED_PR_VIEW_COPY.previewFailed)
            useToastStore().show({ key: JSON.stringify([SAVED_VIEW_COUNT_TOAST_KEY, accountId]), kind: 'error', message: this.countError })
            failed = true
          }
        }
        if (generation !== this.generation || loadGeneration !== this.loadGeneration || countGeneration !== this.countGeneration) return
        if (preview !== null) {
          counted[view.id] = preview
          if (preview.truncated) useMessagesStore().add({ key: `saved-pr-view:${accountId}:${view.id}:matches`,
            identity: { kind: 'saved-pr-view', subject: `${accountId}:${view.id}:matches` },
            severity: 'warning', source: SAVED_PR_VIEW_COPY.listLabel,
            text: SAVED_PR_VIEW_COPY.matchesTruncated(preview.limit), detail: view.name })
          else useMessagesStore().dismissIdentity({ kind: 'saved-pr-view', subject: `${accountId}:${view.id}:matches` })
        }
      }
      if (generation !== this.generation || loadGeneration !== this.loadGeneration || countGeneration !== this.countGeneration) return
      this.matchCounts = counted
      if (!failed) useMessagesStore().dismissKey(JSON.stringify([SAVED_VIEW_COUNT_TOAST_KEY, accountId]))
    },
    async previewMatches(filter: PrQuery): Promise<SavedPrViewMatchPreview | null> {
      const accountId = this.providerAccountId
      if (accountId === null) return null
      return previewSavedPrViewMatches(accountId, filter)
    },
    async previewDraftMatches(filter: PrQuery, subject: string, current: () => boolean): Promise<SavedPrViewMatchPreview | null> {
      const accountId = this.providerAccountId
      if (accountId === null) return null
      try {
        return await previewSavedPrViewMatches(accountId, filter)
      } catch (reason: unknown) {
        if (current() && this.providerAccountId === accountId) useMessagesStore().add({ key: `saved-pr-view-preview:${accountId}:${subject}`,
          identity: { kind: 'saved-pr-view', subject: `${accountId}:${subject}:preview` },
          severity: 'error', source: SAVED_PR_VIEW_COPY.editTitle,
          text: savedPrViewErrorMessage(reason, SAVED_PR_VIEW_COPY.previewFailed) })
        throw reason
      }
    },
    rejectedDraft(entry: Extract<SavedPrViewEntry, { kind: 'rejected' }>): ReturnType<typeof savedPrViewRejectedToDraft> {
      const draft = savedPrViewRejectedToDraft(entry.rejection)
      for (const clause of draft.rejectedClauses) useMessagesStore().add({
        key: JSON.stringify([entry.id, clause]),
        identity: { kind: 'saved-pr-view', subject: JSON.stringify([entry.id, clause]) },
        severity: 'error', source: SAVED_PR_VIEW_COPY.editTitle, text: clause,
      })
      return draft
    },
    select(id: string): void {
      const entry = this.entries.find(candidate => candidate.id === id)
      if (entry === undefined) return
      if (entry.kind !== 'evaluable') {
        usePullRequestDashboardStore().clearSavedView(true)
        return
      }
      if (this.providerAccountId !== null) {
        usePullRequestDashboardStore().setSavedView(this.providerAccountId, entry.view.filter, id)
        useShellStore().navigate({ view: 'repository', surface: 'pullRequests' })
      }
    },
    async runMutation<T>(kind: 'reorder' | 'save' | 'remove', subject: string,
      operation: (accountId: string) => Promise<T>, apply?: (result: T) => void): Promise<boolean> {
      const accountId = this.providerAccountId
      if (accountId === null || this.mutationPending) return false
      const generation = this.generation
      this.mutationPending = true
      try {
        let result: T
        try {
          result = await operation(accountId)
        } catch (reason: unknown) {
          if (generation === this.generation) {
            useToastStore().show({ key: JSON.stringify([SAVED_VIEW_MUTATION_TOAST_KEY, accountId, kind, subject]),
              kind: 'error', message: savedPrViewErrorMessage(reason, SAVED_PR_VIEW_COPY.operationFailed) })
          }
          return false
        }
        if (generation !== this.generation) return false
        useMessagesStore().dismissKey(JSON.stringify([SAVED_VIEW_MUTATION_TOAST_KEY, accountId, kind, subject]))
        apply?.(result)
        const loaded = await this.load()
        return loaded && generation === this.generation
      } finally {
        if (generation === this.generation) this.mutationPending = false
      }
    },
    async reorder(id: string, offset: number): Promise<boolean> {
      if (!this.reorderable) return false
      const ordered = moveSavedPrViewId(this.orderedIds, id, offset)
      if (ordered === null) return false
      return this.runMutation('reorder', id, accountId => reorderSavedPrViews(accountId, ordered))
    },
    async save(view: SavedPrViewInput, onPersisted?: (id: string) => void): Promise<boolean> {
      let savedId: string | null = null
      const saved = await this.runMutation('save', JSON.stringify([view.id, view.name]), accountId => upsertSavedPrView(accountId, view), result => {
        savedId = result.id
        if (this.selectedViewId === result.id && this.providerAccountId !== null) {
          usePullRequestDashboardStore().setSavedView(this.providerAccountId, result.filter, result.id)
        }
        onPersisted?.(result.id)
      })
      if (saved && savedId !== null && this.providerAccountId !== null) {
        const selected = this.views.find(candidate => candidate.id === savedId)
        if (selected !== undefined) {
          usePullRequestDashboardStore().setSavedView(this.providerAccountId, selected.filter, selected.id)
        }
      }
      return saved
    },
    async remove(id: string): Promise<boolean> {
      return this.runMutation('remove', id, accountId => deleteSavedPrView(accountId, id), () => {
        if (this.selectedViewId === id) usePullRequestDashboardStore().clearSavedView(true)
      })
    },
  },
})
