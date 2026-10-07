import { defineStore } from 'pinia'

import { PullRequestApiError, listCachedPullRequests, syncPullRequests } from '@/api/pullRequests'
import { IpcApiError } from '@/api/ipcResult'
import { remoteMatchesWebOrigin, repositoryPathFromSanitizedRemoteUrl } from '@/composables/useRemoteProvider'
import { listSavedPrViewMatches } from '@/api/savedPrViews'
import { PR_AUTO_SYNC } from '@/constants/pullRequestAutoSync'
import { taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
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
const syncPromises = new WeakMap<object, Map<string, Promise<void>>>()

function repositoryKey(repository: ProviderRepository): string {
  return JSON.stringify([repository.connectionId, repository.remoteId])
}

function syncsFor(store: object): Map<string, Promise<void>> {
  const current = syncPromises.get(store)
  if (current !== undefined) return current
  const created = new Map<string, Promise<void>>()
  syncPromises.set(store, created)
  return created
}

function fetchedAtMs(freshness: PrCacheFreshness | null): number | null {
  if (freshness === null || freshness.kind === 'offline') return null
  if (freshness.fetchedAt === null || !Number.isSafeInteger(freshness.fetchedAt)) return null
  const milliseconds = freshness.fetchedAt * PR_AUTO_SYNC.millisecondsPerSecond
  return Number.isSafeInteger(milliseconds) ? milliseconds : null
}

function mappedListFailure(reason: unknown): string {
  if (reason instanceof IpcApiError || reason instanceof PullRequestApiError) {
    if (reason.ipcError.code === 'credential') return PR_DASHBOARD_COPY.listAuthenticationError
    if (reason.ipcError.code === 'validation') return PR_DASHBOARD_COPY.listValidationError
  }
  return PR_DASHBOARD_COPY.listError
}

export interface PullRequestDashboardState {
  repository: ProviderRepository | null
  repoPath: string | null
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
  providerPollIntervalMs: number
  initialSyncPending: boolean
  initialSyncChecked: boolean
  lastSyncStartedAt: Record<string, number>
  retryAfterAt: Record<string, number>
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
    repoPath: null,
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
    providerPollIntervalMs: PR_AUTO_SYNC.minimumIntervalMs,
    initialSyncPending: false,
    initialSyncChecked: false,
    lastSyncStartedAt: {},
    retryAfterAt: {},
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
    setRepository(repository: ProviderRepository, repoPath: string | null = null): void {
      const sameRepository = this.repository !== null && repositoryKey(this.repository) === repositoryKey(repository)
      this.generation++
      if (!sameRepository) this.syncRequestId++
      this.repository = repository
      this.repoPath = repoPath
      if (!sameRepository) {
        this.initialSyncPending = false
        this.initialSyncChecked = false
      }
      this.viewRows = []
      this.items = []
      this.page = 0
      this.hasMore = false
      this.truncated = false
      this.freshness = null
      this.listError = null
      this.selectedIndex = 0
      this.loadState = 'idle'
      if (!sameRepository) {
        this.syncState = 'idle'
        this.syncError = null
        this.lastSyncSummary = null
      }
      void this.reload()
    },
    clearRepository(): void {
      this.generation++
      this.syncRequestId++
      this.repository = null
      this.repoPath = null
      this.activeView = null
      this.items = []
      this.viewRows = []
      this.freshness = null
      this.page = 0
      this.hasMore = false
      this.truncated = false
      this.loadState = 'idle'
      this.listError = null
      this.syncState = 'idle'
      this.syncError = null
      this.lastSyncSummary = null
      this.initialSyncPending = false
      this.initialSyncChecked = false
      this.selectedIndex = 0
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
        if (page === 0 && !this.initialSyncChecked) {
          const fetchedAt = fetchedAtMs(response.freshness)
          this.initialSyncPending = response.freshness.kind !== 'fresh'
            || (fetchedAt !== null && fetchedAt + this.pollIntervalMs() <= Date.now())
          this.initialSyncChecked = true
        }
        if (response.freshness.kind === 'stale' && response.freshness.reason === 'rateLimited') {
          const key = repositoryKey(repository)
          if (this.retryAfterAt[key] === undefined && this.lastSyncStartedAt[key] === undefined) {
            this.retryAfterAt[key] = Date.now() + PR_AUTO_SYNC.failureBackoffMs
          }
        }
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
    pollIntervalMs(): number {
      return Number.isSafeInteger(this.providerPollIntervalMs)
        ? Math.max(this.providerPollIntervalMs, PR_AUTO_SYNC.minimumIntervalMs)
        : PR_AUTO_SYNC.minimumIntervalMs
    },
    nextAutomaticSyncAt(): number | null {
      const repository = this.repository
      if (repository === null || this.loadState !== 'ready' || this.syncState === 'syncing' || !this.initialSyncPending
        || this.lastSyncSummary?.kind === 'unsupported') return null
      const key = repositoryKey(repository)
      const now = Date.now()
      return Math.max(now, this.retryAfterAt[key] ?? 0)
    },
    autoRefresh(force = false): Promise<void> {
      const repository = this.repository
      if (repository === null || this.loadState !== 'ready') return Promise.resolve()
      const key = repositoryKey(repository)
      const due = this.nextAutomaticSyncAt()
      if (Date.now() < (this.retryAfterAt[key] ?? 0) || (!force && (due === null || Date.now() < due))) return Promise.resolve()
      return this.refresh(true)
    },
    onRemoteTransport(repoPath: string, remoteUrl: string): void {
      const repository = this.repository
      if (repository === null || this.repoPath !== repoPath) return
      const path = repositoryPathFromSanitizedRemoteUrl(remoteUrl)
      try {
        const provider = new URL(repository.webUrl)
        const providerPath = repositoryPathFromSanitizedRemoteUrl(repository.webUrl)
        if (path !== null && path === providerPath && remoteMatchesWebOrigin(remoteUrl, provider.origin)) void this.autoRefresh(true)
      } catch {
        return
      }
    },
    async refresh(automatic = false): Promise<void> {
      const repository = this.repository
      if (repository === null) return
      const key = repositoryKey(repository)
      const syncing = syncsFor(this)
      const existing = syncing.get(key)
      if (existing !== undefined) return existing
      const requestId = ++this.syncRequestId
      const repoPath = this.repoPath
      this.lastSyncStartedAt[key] = Date.now()
      this.syncState = 'syncing'
      this.syncError = null
      const run = (async (): Promise<void> => {
        try {
          const summary = await useBackgroundTasksStore().track(
            { kind: 'pr-sync', repoPath, subject: repository.fullPath, identityKey: key },
            () => syncPullRequests(repository),
            { outcome: summary => summary.kind === 'synced' && summary.status === 'failed'
              ? taskFailed(PR_DASHBOARD_COPY.syncError) : { kind: 'settled' } },
          )
          if (requestId !== this.syncRequestId) return
          this.lastSyncSummary = summary
          this.initialSyncPending = summary.kind === 'synced' && summary.status === 'failed'
          await Promise.all([this.reload(), useSavedPrViewsStore().refreshMatchCounts()])
          if (this.initialSyncPending || (this.freshness?.kind === 'stale' && this.freshness.reason === 'rateLimited')) {
            this.retryAfterAt[key] = Date.now() + PR_AUTO_SYNC.failureBackoffMs
          } else delete this.retryAfterAt[key]
        } catch (reason: unknown) {
          this.retryAfterAt[key] = Date.now() + Math.max(this.pollIntervalMs(), PR_AUTO_SYNC.failureBackoffMs)
          if (requestId !== this.syncRequestId) return
          if (!automatic) {
            this.syncError = mappedSyncFailure(reason)
            useToastStore().show({ key: PR_SYNC_ERROR_TOAST_KEY, kind: 'error', message: this.syncError })
          }
          if (!automatic) await this.reload()
        } finally {
          if (requestId === this.syncRequestId) this.syncState = this.syncError === null ? 'idle' : 'error'
        }
      })()
      syncing.set(key, run)
      try { await run } finally { if (syncing.get(key) === run) syncing.delete(key) }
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
