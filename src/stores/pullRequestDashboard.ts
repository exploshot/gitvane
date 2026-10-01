import { defineStore } from 'pinia'

import { PullRequestApiError, listCachedPullRequests, syncPullRequests } from '@/api/pullRequests'
import { IpcApiError } from '@/api/ipcResult'
import { listSavedPrViewMatches } from '@/api/savedPrViews'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import {
  DEFAULT_PR_FILTER,
  DEFAULT_PR_SORT,
  PR_DASHBOARD_COPY,
  PR_LIST_WINDOW_LIMIT,
  PR_PAGE_SIZE,
  PR_SEARCH_MAX_PAGES,
} from '@/constants/pullRequestDashboard'
import type { PrEmptyStateKind, PrFilterPillId, PrSortOptionId } from '@/constants/pullRequestDashboard'
import { useToastStore } from '@/stores/toasts'
import type {
  NormalizedPullRequest,
  PrCacheFreshness,
  PrQueryState,
  PrSyncStatus,
  PrSyncSummary,
  ProviderRepository,
  PrQuery,
  SavedPrViewResultRow,
} from '@/types/generated/bindings'

type PrListLoadState = 'idle' | 'loading' | 'ready' | 'error'
type PrSyncState = 'idle' | 'syncing' | 'error'
const PR_LIST_ERROR_TOAST_KEY = 'pull-request-list-error'
const PR_SYNC_ERROR_TOAST_KEY = 'pull-request-sync-error'

function mappedListFailure(reason: unknown): string {
  if (reason instanceof IpcApiError || reason instanceof PullRequestApiError) {
    if (reason.ipcError.code === 'credential') return PR_DASHBOARD_COPY.listAuthenticationError
    if (reason.ipcError.code === 'validation') return PR_DASHBOARD_COPY.listValidationError
  }
  return PR_DASHBOARD_COPY.listError
}

export interface PullRequestDashboardState {
  repository: ProviderRepository | null
  filter: PrFilterPillId
  sort: PrSortOptionId
  searchQuery: string
  items: NormalizedPullRequest[]
  viewRows: SavedPrViewResultRow[]
  activeView: { accountId: string; filter: PrQuery } | null
  freshness: PrCacheFreshness | null
  truncated: boolean
  page: number
  hasMore: boolean
  loadState: PrListLoadState
  listError: string | null
  syncState: PrSyncState
  syncError: string | null
  lastSyncSummary: PrSyncSummary | null
  selectedIndex: number
  generation: number
  syncRequestId: number
}

const FILTER_TO_STATE: Record<PrFilterPillId, PrQueryState> = {
  open: 'open',
  closed: 'closed',
  merged: 'merged',
}

function mappedSyncFailure(reason: unknown): string {
  if (reason instanceof IpcApiError || reason instanceof PullRequestApiError) {
    if (reason.ipcError.code === 'credential') return PR_DASHBOARD_COPY.syncAuthenticationError
    if (reason.ipcError.code === 'validation') return PR_DASHBOARD_COPY.syncValidationError
  }
  return PR_DASHBOARD_COPY.syncError
}

function sortItems(items: NormalizedPullRequest[], sort: PrSortOptionId): NormalizedPullRequest[] {
  const sorted = [...items]
  if (sort === 'numberAsc') sorted.sort((a, b) => a.number - b.number)
  else if (sort === 'titleAsc') sorted.sort((a, b) => a.title.localeCompare(b.title))
  else sorted.sort((a, b) => b.number - a.number)
  return sorted
}

function matchesQuery(item: NormalizedPullRequest, query: string): boolean {
  if (query.length === 0) return true
  const needle = query.toLocaleLowerCase()
  return item.title.toLocaleLowerCase().includes(needle) || (item.author ?? '').toLocaleLowerCase().includes(needle)
}

export const usePullRequestDashboardStore = defineStore('pullRequestDashboard', {
  state: (): PullRequestDashboardState => ({
    repository: null,
    filter: DEFAULT_PR_FILTER,
    sort: DEFAULT_PR_SORT,
    searchQuery: '',
    items: [],
    viewRows: [],
    activeView: null,
    freshness: null,
    truncated: false,
    page: 0,
    hasMore: false,
    loadState: 'idle',
    listError: null,
    syncState: 'idle',
    syncError: null,
    lastSyncSummary: null,
    selectedIndex: 0,
    generation: 0,
    syncRequestId: 0,
  }),
  getters: {
    displayItems(state): NormalizedPullRequest[] {
      return sortItems(state.items.filter(item => matchesQuery(item, state.searchQuery)), state.sort)
    },
    selectedItem(): NormalizedPullRequest | null {
      return this.displayItems[this.selectedIndex] ?? null
    },
    syncUnsupported(state): boolean {
      return state.lastSyncSummary?.kind === 'unsupported'
    },
    syncStatus(state): PrSyncStatus | null {
      return state.lastSyncSummary?.kind === 'synced' ? state.lastSyncSummary.status : null
    },
    emptyState(state): PrEmptyStateKind {
      if (this.displayItems.length > 0) return 'none'
      if (state.syncState === 'error') return 'syncError'
      if (this.syncUnsupported) return 'syncUnsupported'
      if (state.loadState === 'error') return 'listError'
      if (state.loadState === 'loading') return 'loading'
      if (state.loadState !== 'ready') return 'none'
      if (state.freshness?.kind === 'offline') return 'offline'
      if (state.items.length > 0) return 'filteredOut'
      return 'noOpenPrs'
    },
  },
  actions: {
    setRepository(repository: ProviderRepository): void {
      this.generation++
      this.syncRequestId++
      this.repository = repository
      this.viewRows = []
      this.items = []
      this.page = 0
      this.hasMore = false
      this.truncated = false
      this.freshness = null
      this.listError = null
      this.selectedIndex = 0
      this.loadState = 'idle'
      this.syncState = 'idle'
      this.syncError = null
      this.lastSyncSummary = null
      void this.reload()
    },
    setFilter(filter: PrFilterPillId): void {
      if (this.filter === filter && this.activeView === null && useSavedPrViewsStore().selectedViewId === null) return
      this.clearSavedView()
      this.generation++
      this.filter = filter
      this.viewRows = []
      this.items = []
      this.page = 0
      this.hasMore = false
      this.truncated = false
      this.listError = null
      this.selectedIndex = 0
      void this.reload()
    },
    clearSavedView(reload = false): void {
      useSavedPrViewsStore().selectedViewId = null
      if (this.activeView === null) return
      this.generation++
      this.activeView = null
      this.viewRows = []
      this.items = []
      this.page = 0
      this.hasMore = false
      this.truncated = false
      this.selectedIndex = 0
      if (reload) void this.reload()
    },
    setSavedView(accountId: string, filter: PrQuery, viewId: string | null = null): void {
      this.generation++
      useSavedPrViewsStore().selectedViewId = viewId
      this.activeView = { accountId, filter }
      this.searchQuery = ''
      this.items = []
      this.viewRows = []
      this.page = 0
      this.hasMore = false
      this.truncated = false
      this.listError = null
      this.selectedIndex = 0
      void this.reload()
    },
    setSort(sort: PrSortOptionId): void {
      if (this.sort === sort) return
      this.sort = sort
      if (sort !== DEFAULT_PR_SORT) void this.loadSearchResults()
    },
    setSearchQuery(query: string): void {
      this.generation++
      this.searchQuery = query
      this.selectedIndex = 0
      if (query.length > 0) void this.loadSearchResults()
      else if (this.loadState === 'loading') void this.reload()
    },
    async loadPage(page: number): Promise<void> {
      const repository = this.repository
      if (repository === null && this.activeView === null) return
      if (page === 0) this.generation++
      const generation = this.generation
      this.loadState = 'loading'
      this.listError = null
      try {
        if (this.activeView !== null) {
          const response = await listSavedPrViewMatches(this.activeView.accountId, this.activeView.filter)
          if (generation !== this.generation) return
          this.items = response.rows.map(row => row.pullRequest)
          this.viewRows = response.rows
          this.freshness = null
          this.truncated = response.truncated
          this.hasMore = false
          this.page = 0
          this.loadState = 'ready'
          this.selectedIndex = Math.min(this.selectedIndex, Math.max(0, this.displayItems.length - 1))
          return
        }
        if (repository === null) return
        const response = await listCachedPullRequests(repository, FILTER_TO_STATE[this.filter], page, PR_PAGE_SIZE)
        if (generation !== this.generation) return
        this.items = page === 0 ? response.items : [...this.items, ...response.items]
        this.freshness = response.freshness
        this.truncated = response.truncated
        this.hasMore = response.returned === response.limit && (page + 1) * response.limit <= PR_LIST_WINDOW_LIMIT
        this.page = page
        this.loadState = 'ready'
        this.selectedIndex = Math.min(this.selectedIndex, Math.max(0, this.displayItems.length - 1))
      } catch (reason: unknown) {
        if (generation !== this.generation) return
        this.loadState = 'error'
        this.listError = mappedListFailure(reason)
        useToastStore().show({ key: PR_LIST_ERROR_TOAST_KEY, kind: 'error', message: this.listError })
      }
    },
    async loadMore(): Promise<void> {
      if (!this.hasMore || this.loadState === 'loading') return
      await this.loadPage(this.page + 1)
    },
    async loadSearchResults(): Promise<void> {
      const generation = this.generation
      const lastPage = this.page + PR_SEARCH_MAX_PAGES
      while (generation === this.generation && this.hasMore
        && this.loadState !== 'loading' && this.page < lastPage) {
        const before = this.page
        await this.loadPage(this.page + 1)
        if (this.loadState === 'error' || this.page === before) return
      }
    },
    async reload(): Promise<void> {
      const generation = this.generation + 1
      await this.loadPage(0)
      if (generation !== this.generation) return
      if (this.searchQuery.length > 0 || this.sort !== DEFAULT_PR_SORT) await this.loadSearchResults()
    },
    async refresh(): Promise<void> {
      const repository = this.repository
      if (repository === null) return
      const requestId = ++this.syncRequestId
      this.syncState = 'syncing'
      this.syncError = null
      try {
        const summary = await syncPullRequests(repository)
        if (requestId !== this.syncRequestId) return
        this.lastSyncSummary = summary
      } catch (reason: unknown) {
        if (requestId !== this.syncRequestId) return
        this.syncError = mappedSyncFailure(reason)
        useToastStore().show({ key: PR_SYNC_ERROR_TOAST_KEY, kind: 'error', message: this.syncError })
      } finally {
        if (requestId === this.syncRequestId) this.syncState = this.syncError === null ? 'idle' : 'error'
      }
      if (requestId !== this.syncRequestId) return
      await Promise.all([this.reload(), useSavedPrViewsStore().refreshMatchCounts()])
    },
    selectNext(): void {
      const count = this.displayItems.length
      if (count === 0) return
      this.selectedIndex = Math.min(count - 1, this.selectedIndex + 1)
    },
    selectPrevious(): void {
      if (this.displayItems.length === 0) return
      this.selectedIndex = Math.max(0, this.selectedIndex - 1)
    },
    selectIndex(index: number): void {
      const count = this.displayItems.length
      if (count === 0) return
      this.selectedIndex = Math.max(0, Math.min(count - 1, index))
    },
  },
})
