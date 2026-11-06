import { defineStore } from 'pinia'
import { markRaw } from 'vue'

import { PullRequestApiError, listCachedPullRequests, syncPullRequests } from '@/api/pullRequests'
import { invalidateProviderMapping } from '@/composables/providerRepositoryMappingCache'
import { IpcApiError } from '@/api/ipcResult'
import { remoteMatchesWebOrigin, repositoryPathFromSanitizedRemoteUrl } from '@/composables/useRemoteProvider'
import { listSavedPrViewMatches } from '@/api/savedPrViews'
import { PR_AUTO_SYNC } from '@/constants/pullRequestAutoSync'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import {
  DEFAULT_PR_FILTER,
  DEFAULT_PR_SORT,
  PR_DASHBOARD_COPY,
  PR_STALE_REASON_COPY,
  PR_SYNC_STATUS_COPY,
  PR_LIST_WINDOW_LIMIT,
  PR_PAGE_SIZE,
  PR_SEARCH_MAX_PAGES,
} from '@/constants/pullRequestDashboard'
import type { PrEmptyStateKind, PrFilterPillId, PrSortOptionId } from '@/constants/pullRequestDashboard'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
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

interface RepositorySyncSchedule {
  connectionId: string
  lastSyncedAt: number | null
  nextDueAt: number
  backoffUntil: number
  inFlight: Promise<void> | null
  pendingFollowUp: boolean
}

function repositoryKey(repository: ProviderRepository): string {
  return JSON.stringify([repository.connectionId, repository.remoteId])
}

function fetchedAtMs(freshness: PrCacheFreshness | null): number | null {
  if (freshness === null || freshness.kind === 'offline') return null
  if (freshness.fetchedAt === null || !Number.isSafeInteger(freshness.fetchedAt)) return null
  const milliseconds = freshness.fetchedAt * MILLISECONDS_PER_SECOND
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
  automaticSyncEnabled: boolean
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
  providerPollIntervalsMs: Record<string, number>
  syncSchedules: Record<string, RepositorySyncSchedule>
}

const FILTER_TO_STATE: Record<Exclude<PrFilterPillId, 'all'>, PrQueryState> = {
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
    automaticSyncEnabled: true,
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
    providerPollIntervalsMs: {},
    syncSchedules: {},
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
    setAutomaticSyncEnabled(enabled: boolean): void {
      this.automaticSyncEnabled = enabled
    },
    setRepository(repository: ProviderRepository, repoPath: string | null = null): void {
      const sameRepository = this.repository !== null && repositoryKey(this.repository) === repositoryKey(repository)
      this.generation++
      this.repository = repository
      this.repoPath = repoPath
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
        this.syncState = this.syncSchedules[repositoryKey(repository)]?.inFlight ? 'syncing' : 'idle'
        this.syncError = null
        this.lastSyncSummary = null
      }
      void this.reload()
    },
    clearRepository(): void {
      this.generation++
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
      const failureKey = JSON.stringify([PR_LIST_ERROR_TOAST_KEY, this.activeView?.accountId ?? repository?.connectionId,
        this.activeView?.filter ?? repository?.remoteId, this.activeView === null ? this.filter : null, page])
      const retryAvailable = () => JSON.stringify([PR_LIST_ERROR_TOAST_KEY,
        this.activeView?.accountId ?? this.repository?.connectionId,
        this.activeView?.filter ?? this.repository?.remoteId, this.activeView === null ? this.filter : null, page]) === failureKey
      if (page === 0) this.generation++
      const generation = this.generation
      this.loadState = 'loading'
      this.listError = null
      try {
        if (this.activeView !== null) {
          const activeView = this.activeView
          const response = await listSavedPrViewMatches(activeView.accountId, activeView.filter)
          if (generation !== this.generation) return
          this.items = response.rows.map(row => row.pullRequest)
          this.viewRows = response.rows
          this.freshness = null
          this.truncated = response.truncated
          if (response.truncated) useBackgroundTasksStore().warn({ kind: 'pr-sync',
            subject: PR_DASHBOARD_COPY.loading, identityKey: activeView.accountId }, PR_DASHBOARD_COPY.truncated)
          this.hasMore = false
          this.page = 0
          this.loadState = 'ready'
          useMessagesStore().dismissKey(failureKey)
          this.selectedIndex = Math.min(this.selectedIndex, Math.max(0, this.displayItems.length - 1))
          return
        }
        if (repository === null) return
        const stateFilter = this.filter === 'all' ? null : FILTER_TO_STATE[this.filter]
        const response = await listCachedPullRequests(repository, stateFilter, page, PR_PAGE_SIZE)
        if (generation !== this.generation) return
        const wasRateLimited = this.freshness?.kind === 'stale' && this.freshness.reason === 'rateLimited'
        this.items = page === 0 ? response.items : [...this.items, ...response.items]
        this.freshness = response.freshness
        if (page === 0 && response.freshness.kind === 'stale' && response.freshness.reason !== 'refreshInProgress') {
          useBackgroundTasksStore().warn({ kind: 'pr-sync', repoPath: this.repoPath,
            subject: repository.fullPath, identityKey: repositoryKey(repository) },
          PR_DASHBOARD_COPY.staleUnknown(repository.fullPath, PR_STALE_REASON_COPY[response.freshness.reason]))
        } else if (page === 0 && response.freshness.kind === 'offline') {
          useBackgroundTasksStore().warn({ kind: 'pr-sync', repoPath: this.repoPath,
            subject: repository.fullPath, identityKey: repositoryKey(repository) }, PR_DASHBOARD_COPY.offline)
        }
        const schedule = this.syncSchedules[repositoryKey(repository)]
        if (page === 0 && schedule === undefined) {
          const fetchedAt = fetchedAtMs(response.freshness)
          const rateLimited = response.freshness.kind === 'stale' && response.freshness.reason === 'rateLimited'
          const failureBackoffMs = Math.max(PR_AUTO_SYNC.failureBackoffMs, this.pollIntervalMs(repository.connectionId))
          this.syncSchedules[repositoryKey(repository)] = {
            connectionId: repository.connectionId,
            lastSyncedAt: fetchedAt,
            nextDueAt: rateLimited ? Date.now() + failureBackoffMs
              : response.freshness.kind === 'stale' ? Date.now()
                : fetchedAt === null ? Date.now() : fetchedAt + this.pollIntervalMs(repository.connectionId),
            backoffUntil: rateLimited ? Date.now() + failureBackoffMs : 0,
            inFlight: null,
            pendingFollowUp: false,
          }
        } else if (page === 0 && schedule !== undefined && !wasRateLimited && response.freshness.kind === 'stale'
          && response.freshness.reason === 'rateLimited') {
          schedule.backoffUntil = Date.now() + Math.max(PR_AUTO_SYNC.failureBackoffMs, this.pollIntervalMs(repository.connectionId))
          schedule.nextDueAt = schedule.backoffUntil
        }
        this.truncated = response.truncated
        if (response.truncated) useBackgroundTasksStore().warn({ kind: 'pr-sync',
          subject: PR_DASHBOARD_COPY.loading, identityKey: repository.remoteId }, PR_DASHBOARD_COPY.truncated)
        this.hasMore = response.returned === response.limit && (page + 1) * response.limit <= PR_LIST_WINDOW_LIMIT
        this.page = page
        this.loadState = 'ready'
        useMessagesStore().dismissKey(failureKey)
        this.selectedIndex = Math.min(this.selectedIndex, Math.max(0, this.displayItems.length - 1))
      } catch (reason: unknown) {
        if (generation !== this.generation) return
        this.loadState = 'error'
        this.listError = mappedListFailure(reason)
        useToastStore().show({ key: failureKey, kind: 'error', message: this.listError,
          failure: { kind: 'pr-list', provider: this.activeView?.accountId ?? repository?.connectionId,
            repository: repository?.fullPath },
          action: { label: BACKGROUND_TASK_COPY.retry, identity: failureKey,
            disabled: () => !retryAvailable(),
            run: async () => { if (retryAvailable()) await this.loadPage(page) } } })
      } finally {
        if (generation === this.generation && this.loadState === 'ready' && this.repository !== null) {
          const schedule = this.syncSchedules[repositoryKey(this.repository)]
          if (schedule?.pendingFollowUp && schedule.inFlight === null) void this.schedule(true, true)
        }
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
    pollIntervalMs(connectionId?: string): number {
      const selectedConnectionId = connectionId ?? this.repository?.connectionId
      const intervalMs = selectedConnectionId === undefined ? undefined : this.providerPollIntervalsMs[selectedConnectionId]
      return intervalMs !== undefined && Number.isSafeInteger(intervalMs)
        ? Math.max(intervalMs, PR_AUTO_SYNC.minimumIntervalMs)
        : PR_AUTO_SYNC.minimumIntervalMs
    },
    setProviderPollIntervalMs(connectionId: string, intervalMs: number): void {
      const previous = this.pollIntervalMs(connectionId)
      this.providerPollIntervalsMs[connectionId] = intervalMs
      const next = this.pollIntervalMs(connectionId)
      for (const schedule of Object.values(this.syncSchedules)) {
        if (schedule.connectionId === connectionId && schedule.inFlight === null
          && schedule.backoffUntil > Date.now() && next > previous) {
          schedule.backoffUntil = Math.max(schedule.backoffUntil, Date.now() + next)
          schedule.nextDueAt = schedule.backoffUntil
        } else if (schedule.connectionId === connectionId && schedule.lastSyncedAt !== null && schedule.inFlight === null
          && schedule.nextDueAt === schedule.lastSyncedAt + previous) {
          schedule.nextDueAt = schedule.lastSyncedAt + next
        }
      }
    },
    nextAutomaticSyncAt(): number | null {
      const repository = this.repository
      if (!this.automaticSyncEnabled || repository === null || this.loadState !== 'ready') return null
      const schedule = this.syncSchedules[repositoryKey(repository)]
      return schedule === undefined || schedule.inFlight !== null
        || (this.lastSyncSummary?.kind === 'unsupported' && !schedule.pendingFollowUp) ? null
        : schedule.pendingFollowUp ? Math.max(Date.now(), schedule.backoffUntil) : schedule.nextDueAt
    },
    autoRefresh(): Promise<void> {
      if (!this.automaticSyncEnabled) return Promise.resolve()
      return this.schedule(true)
    },
    triggerRefresh(): Promise<void> {
      if (!this.automaticSyncEnabled) return Promise.resolve()
      return this.schedule(true, true)
    },
    onRemoteTransport(repoPath: string, remoteUrl: string): void {
      const repository = this.repository
      if (repository === null || this.repoPath !== repoPath) return
      const path = repositoryPathFromSanitizedRemoteUrl(remoteUrl)
      try {
        const provider = new URL(repository.webUrl)
        const providerPath = repositoryPathFromSanitizedRemoteUrl(repository.webUrl)
        if (path !== null && path === providerPath && remoteMatchesWebOrigin(remoteUrl, provider.origin)) void this.triggerRefresh()
      } catch {
        return
      }
    },
    refresh(): Promise<void> {
      return this.schedule(false)
    },
    schedule(automatic: boolean, event = false): Promise<void> {
      if (automatic && !this.automaticSyncEnabled) return Promise.resolve()
      const repository = this.repository
      if (repository === null) return Promise.resolve()
      const key = repositoryKey(repository)
      if (automatic && !event && this.loadState !== 'ready' && !this.syncSchedules[key]?.inFlight) return Promise.resolve()
      if (this.syncSchedules[key] === undefined) {
        this.syncSchedules[key] = {
          connectionId: repository.connectionId, lastSyncedAt: null,
          nextDueAt: Date.now(), backoffUntil: 0, inFlight: null, pendingFollowUp: false,
        }
      }
      const schedule = this.syncSchedules[key]
      if (event) schedule.pendingFollowUp = true
      if (!automatic) schedule.nextDueAt = Date.now()
      if (schedule.inFlight !== null) {
        if (!automatic) schedule.pendingFollowUp = true
        this.syncState = 'syncing'
        return schedule.inFlight
      }
      if (automatic && (this.loadState !== 'ready'
        || (this.lastSyncSummary?.kind === 'unsupported' && !schedule.pendingFollowUp)
        || Date.now() < schedule.backoffUntil
        || (!schedule.pendingFollowUp && Date.now() < schedule.nextDueAt))) return Promise.resolve()
      const repoPath = this.repoPath
      const startedAt = Date.now()
      schedule.nextDueAt = startedAt + this.pollIntervalMs(repository.connectionId)
      schedule.pendingFollowUp = false
      this.syncState = 'syncing'
      this.syncError = null
      const run = (async (): Promise<void> => {
        try {
          const summary = await useBackgroundTasksStore().track(
            { phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'pr-sync', repoPath, subject: repository.fullPath, identityKey: key },
            () => syncPullRequests(repository),
            { outcome: summary => summary.kind === 'synced' && summary.status === 'failed'
              ? taskFailed(PR_DASHBOARD_COPY.syncError) : { kind: 'settled' },
            retry: { available: () => this.repository !== null && repositoryKey(this.repository) === key
              && this.repoPath === repoPath,
            run: () => { if (this.repository !== null && repositoryKey(this.repository) === key
              && this.repoPath === repoPath) void this.refresh() } } },
          )
          const current = this.repository !== null && repositoryKey(this.repository) === key
          if (current) {
            this.lastSyncSummary = summary
            await Promise.all([this.reload(), useSavedPrViewsStore().refreshMatchCounts()])
          }
          const failed = summary.kind === 'synced' && summary.status === 'failed'
          if (summary.kind === 'unsupported') useBackgroundTasksStore().warn({ kind: 'pr-sync', repoPath,
            subject: repository.fullPath, identityKey: key }, PR_DASHBOARD_COPY.syncUnsupported)
          else if (summary.kind === 'synced' && summary.status === 'partial') useBackgroundTasksStore().warn({ kind: 'pr-sync', repoPath,
            subject: repository.fullPath, identityKey: key }, PR_SYNC_STATUS_COPY.partial)
          const rateLimited = current && this.freshness?.kind === 'stale' && this.freshness.reason === 'rateLimited'
          if (failed || rateLimited) {
            schedule.backoffUntil = Date.now() + Math.max(PR_AUTO_SYNC.failureBackoffMs, this.pollIntervalMs(repository.connectionId))
            schedule.nextDueAt = schedule.backoffUntil
          }
          else {
            schedule.backoffUntil = 0
            schedule.lastSyncedAt = Date.now()
            schedule.nextDueAt = schedule.lastSyncedAt + this.pollIntervalMs(repository.connectionId)
          }
        } catch (reason: unknown) {
          schedule.backoffUntil = Date.now() + Math.max(this.pollIntervalMs(repository.connectionId), PR_AUTO_SYNC.failureBackoffMs)
          schedule.nextDueAt = schedule.backoffUntil
          if (this.repository === null || repositoryKey(this.repository) !== key) return
          this.syncError = mappedSyncFailure(reason)
          if (!automatic) await this.reload()
        } finally {
          if (this.repository !== null && repositoryKey(this.repository) === key) {
            this.syncState = this.syncError === null ? 'idle' : 'error'
          }
          if (!automatic) invalidateProviderMapping(repoPath ?? undefined)
        }
      })()
      schedule.inFlight = markRaw(run)
      return run.finally(() => {
        if (schedule.inFlight === run) schedule.inFlight = null
        if (this.repository !== null && repositoryKey(this.repository) === key) {
          if (schedule.pendingFollowUp) void this.schedule(true, true)
        }
      })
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
