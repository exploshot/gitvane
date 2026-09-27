import { defineStore } from 'pinia'

import {
  SavedPrViewApiError,
  deleteSavedPrView,
  listSavedPrViews,
  previewSavedPrViewMatches,
  reorderSavedPrViews,
  upsertSavedPrView,
} from '@/api/savedPrViews'
import { projectSavedPrViewToList } from '@/composables/savedPrViewFilter'
import {
  mergeSavedPrViewEntries,
  moveSavedPrViewId,
  savedPrViewOrderedIds,
} from '@/composables/savedPrViewOrder'
import type { SavedPrViewEntry } from '@/composables/savedPrViewOrder'
import { SAVED_PR_VIEW_COPY, SAVED_PR_VIEW_COUNT_BUDGET } from '@/constants/savedPrViews'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { errorMessage } from '@/utils/ipcError'
import type {
  PrQuery,
  SavedPrViewDto,
  SavedPrViewInput,
  SavedPrViewMatchPreview,
  SavedPrViewRejectionDto,
} from '@/types/generated/bindings'

export type SavedPrViewLoadState = 'idle' | 'loading' | 'ready' | 'error'

export type SavedPrViewApplication = 'exact' | 'partial' | 'none'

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
  mutationError: string | null
  generation: number
  loadGeneration: number
  countGeneration: number
}

function failureMessage(reason: unknown): string {
  if (reason instanceof SavedPrViewApiError) return reason.ipcError.message
  return errorMessage(reason, SAVED_PR_VIEW_COPY.operationFailed)
}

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
    mutationError: null,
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
    selectedApplication(): SavedPrViewApplication {
      const entry = this.selectedEntry
      if (entry === null || entry.kind !== 'evaluable') return 'none'
      const projection = projectSavedPrViewToList(entry.view.filter)
      if (projection.exact) return 'exact'
      return projection.pill === null ? 'none' : 'partial'
    },
  },
  actions: {
    setAccount(providerAccountId: string | null): void {
      if (this.providerAccountId === providerAccountId) return
      this.generation++
      this.providerAccountId = providerAccountId
      this.views = []
      this.rejected = []
      this.limit = 0
      this.truncated = false
      this.selectedViewId = null
      this.matchCounts = {}
      this.loadError = null
      this.countError = null
      this.mutationError = null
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
        this.views = page.views
        this.rejected = page.rejected
        this.limit = page.limit
        this.truncated = page.truncated
        this.matchCounts = {}
        this.countError = null
        this.loadState = 'ready'
        if (this.selectedViewId !== null && this.selectedEntry === null) this.selectedViewId = null
      } catch (reason: unknown) {
        if (generation !== this.generation || loadGeneration !== this.loadGeneration) return false
        this.loadState = 'error'
        this.loadError = failureMessage(reason)
        return false
      }
      await this.refreshMatchCounts()
      return generation === this.generation && loadGeneration === this.loadGeneration && this.loadState === 'ready'
    },
    async refreshMatchCounts(): Promise<void> {
      const generation = this.generation
      const loadGeneration = this.loadGeneration
      const countGeneration = ++this.countGeneration
      const counted: Record<string, SavedPrViewMatchPreview> = {}
      this.countError = null
      for (const view of this.views.slice(0, SAVED_PR_VIEW_COUNT_BUDGET)) {
        let preview: SavedPrViewMatchPreview | null = null
        try {
          preview = await this.previewMatches(view.filter)
        } catch (reason: unknown) {
          if (generation === this.generation && loadGeneration === this.loadGeneration && countGeneration === this.countGeneration) {
            this.countError = failureMessage(reason)
          }
        }
        if (generation !== this.generation || loadGeneration !== this.loadGeneration || countGeneration !== this.countGeneration) return
        if (preview !== null) counted[view.id] = preview
      }
      if (generation !== this.generation || loadGeneration !== this.loadGeneration || countGeneration !== this.countGeneration) return
      this.matchCounts = counted
    },
    async previewMatches(filter: PrQuery): Promise<SavedPrViewMatchPreview | null> {
      const accountId = this.providerAccountId
      if (accountId === null) return null
      return previewSavedPrViewMatches(accountId, filter)
    },
    select(id: string): void {
      const entry = this.entries.find(candidate => candidate.id === id)
      if (entry === undefined) return
      this.selectedViewId = id
      if (entry.kind !== 'evaluable') return
      const projection = projectSavedPrViewToList(entry.view.filter)
      if (projection.pill !== null) usePullRequestDashboardStore().setFilter(projection.pill)
    },
    async runMutation<T>(operation: (accountId: string) => Promise<T>, apply?: (result: T) => void): Promise<boolean> {
      const accountId = this.providerAccountId
      if (accountId === null || this.mutationPending) return false
      const generation = this.generation
      this.mutationPending = true
      this.mutationError = null
      try {
        let result: T
        try {
          result = await operation(accountId)
        } catch (reason: unknown) {
          if (generation === this.generation) this.mutationError = failureMessage(reason)
          return false
        }
        if (generation !== this.generation) return false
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
      return this.runMutation(accountId => reorderSavedPrViews(accountId, ordered))
    },
    async save(view: SavedPrViewInput, onPersisted?: (id: string) => void): Promise<boolean> {
      return this.runMutation(accountId => upsertSavedPrView(accountId, view), saved => {
        this.selectedViewId = saved.id
        onPersisted?.(saved.id)
      })
    },
    async remove(id: string): Promise<boolean> {
      return this.runMutation(accountId => deleteSavedPrView(accountId, id), () => {
        if (this.selectedViewId === id) this.selectedViewId = null
      })
    },
  },
})
