import { isCredentialPending } from '@/utils/transientErrors'
import { defineStore } from 'pinia'
import { toRaw } from 'vue'
import { listen } from '@tauri-apps/api/event'

import {
  getPrInboxLastUsedFilter,
  inboxRowIdentity,
  listPullRequestInbox,
  listSavedPrInboxFilters,
  deleteSavedPrInboxFilter,
  setPrInboxLastUsedFilter,
  sweepPullRequestInbox,
  upsertSavedPrInboxFilter,
  PR_INBOX_LIST_LIMIT,
  PullRequestInboxApiError,
  isPrFactRefreshEvent,
  isPrInboxChangedEvent,
  PR_FACT_REFRESH_EVENT,
  PR_INBOX_CHANGED_EVENT,
} from '@/api/pullRequestInbox'
import { retryCredentialStore } from '@/api/credentialStore'
import { prInboxAccountFailureMessageKey, prInboxAccountMessageKey, prInboxAccountRateLimitMessageKey } from '@/constants/pullRequestInboxMessages'
import { rankPullRequestInbox } from '@/api/reviewAnalysis'
import {
  DASHBOARD_PR_COPY,
  DASHBOARD_PR_EVENT_ERROR_KEY,
  DASHBOARD_PR_FILTER,
  DASHBOARD_PR_LIMIT,
  DASHBOARD_PR_LOAD_ERROR_KEY,
  DASHBOARD_PR_MESSAGE_SUBJECT,
  DASHBOARD_PR_SYNC_ERROR_KEY,
} from '@/constants/dashboardPullRequests'
import { savedPrViewClauseToQuery, savedPrViewDraftToQuery, savedPrViewQueryToDraft } from '@/composables/savedPrViewFilter'
import type { SavedPrViewDraft } from '@/composables/savedPrViewFilter'
import type { SavedPrViewRepositoryOption } from '@/constants/savedPrViews'
import {
  PR_INBOX_CLAUSE_FIELDS,
  PR_INBOX_COPY,
  PR_INBOX_COUNT_ONLY_LIMIT,
  PR_INBOX_COUNT_ERROR_TOAST_KEY,
  PR_INBOX_DELETE_FILTER_ERROR_TOAST_KEY,
  PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY,
  PR_INBOX_BUCKETS,
  PR_INBOX_DEFAULT_BUCKET,
  PR_INBOX_FIRST_SORT_ORDER,
  PR_INBOX_LOAD_ERROR_TOAST_KEY,
  PR_INBOX_POLL,
  PR_INBOX_SERVER_STAMPED_AT,
  PR_INBOX_SORT_ORDER_STEP,
  PR_INBOX_STALE_REASON_COPY,
  PR_INBOX_SYNC_ERROR_TOAST_KEY,
  PR_INBOX_SAVE_FILTER_ERROR_TOAST_KEY,
  PR_INBOX_SELECT_FILTER_ERROR_KEY,
  providerFailureCopy,
  rateLimitFailureCopy,
  rateLimitProviderLabel,
} from '@/constants/pullRequestInbox'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { errorMessage, ipcErrorCode, isNonFailureOperation } from '@/utils/ipcError'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { credentialCauseForCode } from '@/utils/credentialCauses'
import { PR_DASHBOARD_COPY } from '@/constants/pullRequestDashboard'
import type {
  PrInboxAccountStatus,
  PrInboxBucket,
  PrInboxFilter,
  PrInboxPage,
  PrInboxRow,
  PrInboxSyncSummary,
  RankedInboxRow,
  SavedPrInboxFilterDto,
} from '@/types/generated/bindings'

export function isRateLimitedStatus(status: PrInboxAccountStatus): boolean {
  return status.state.kind === 'failed' && typeof status.state.reason === 'object'
    && 'rateLimited' in status.state.reason
}

type PrInboxPages = Record<PrInboxBucket, PrInboxPage | null>

function knownBucketAccounts(sources: readonly PrInboxPages[]): PrInboxAccountStatus[] | null {
  const known = PR_INBOX_BUCKETS.map(bucket => sources.map(source => source[bucket]).find(page => page !== null)?.accounts)
  return known.every(accounts => accounts !== undefined) ? known.flat() : null
}

function publishAccountFailures(pages: readonly PrInboxPage[], knowledge: readonly PrInboxPages[]): void {
  const messages = useMessagesStore()
  const providers = useProvidersStore()
  const seenFailures = new Set<string>()
  const statuses = pages.flatMap(page => page.accounts)
  const knownAccounts = knownBucketAccounts(knowledge)
  const rateLimitedConnections = new Set((knownAccounts ?? []).filter(isRateLimitedStatus).map(status => status.connectionId))
  if (knownAccounts !== null) {
    for (const connectionId of new Set(statuses.map(status => status.connectionId))) {
      if (!rateLimitedConnections.has(connectionId)) messages.dismissKey(prInboxAccountRateLimitMessageKey(connectionId))
    }
  }
  for (const status of statuses) {
    const subject = prInboxAccountMessageKey(status.connectionId, status.bucket)
    const failureSubject = prInboxAccountFailureMessageKey(status.connectionId, status.bucket)
    const teamSubject = `${subject}:team-membership`
    if (status.state.kind === 'complete') {
      messages.dismissKey(subject)
      messages.dismissKey(failureSubject)
    }
    if (status.teamMembership?.kind !== 'refreshFailed' && status.teamMembership?.kind !== 'unavailable') {
      messages.dismissKey(teamSubject)
    }
    if (status.state.kind !== 'complete' && status.state.kind !== 'credentialPending'
      && !(status.state.kind === 'reconnectRequired'
        && providers.accountStates.some(state => state.account.connectionId === status.connectionId
          && state.kind === 'credentialPending'))) {
      if (status.state.kind === 'failed') {
        const reason = status.state.reason
        const rateLimited = typeof reason === 'object' && 'rateLimited' in reason
        const failureKey = rateLimited ? prInboxAccountRateLimitMessageKey(status.connectionId) : failureSubject
        if (!seenFailures.has(failureKey)) {
          seenFailures.add(failureKey)
          const account = providers.accounts.find(candidate => candidate.connectionId === status.connectionId)
          const text = rateLimited
            ? rateLimitFailureCopy(rateLimitProviderLabel(account?.kind), reason.rateLimited.resetAt)
            : PR_INBOX_COPY.failed(typeof reason === 'string'
              ? PR_INBOX_STALE_REASON_COPY[reason] : providerFailureCopy(reason.provider))
          messages.add({ key: failureKey, identity: { kind: 'pr-inbox-account', subject: failureKey },
            failure: { kind: 'pr-inbox-account', provider: status.connectionId },
            severity: 'error', source: PR_INBOX_COPY.tabs, text }, { stable: rateLimited })
        }
      } else if (status.state.kind === 'reconnectRequired' || status.state.kind === 'neverSynced' || status.state.kind === 'truncated') {
        messages.add({ key: subject, identity: { kind: 'pr-inbox-account', subject },
          severity: 'warning', source: PR_INBOX_COPY.tabs,
          text: status.state.kind === 'reconnectRequired' ? PR_INBOX_COPY.reconnect
            : status.state.kind === 'neverSynced' ? PR_INBOX_COPY.neverSynced : PR_INBOX_COPY.accountTruncated })
      }
    }
    if (status.teamMembership?.kind === 'refreshFailed' || status.teamMembership?.kind === 'unavailable') {
      messages.add({ key: teamSubject, identity: { kind: 'pr-inbox-account', subject: teamSubject },
        severity: 'warning', source: PR_INBOX_COPY.tabs,
        text: status.teamMembership.kind === 'refreshFailed' ? PR_INBOX_COPY.teamRefreshFailed : PR_INBOX_COPY.teamUnavailable })
    }
  }
}

interface PullRequestInboxState {
  bucket: PrInboxBucket | null
  pages: Record<PrInboxBucket, PrInboxPage | null>
  dashboardPages: Record<PrInboxBucket, PrInboxPage | null>
  dashboardLoading: boolean
  dashboardSyncing: boolean
  dashboardError: string | null
  dashboardSyncError: string | null
  dashboardGeneration: number
  dashboardAccountKey: string | null
  dashboardInitialRefreshKey: string | null
  loading: boolean
  syncing: boolean
  polling: boolean
  nextPollAt: number
  pollIntervalMs: number
  error: string | null
  errorCode: string | null
  statusRefreshError: string | null
  unfilteredCounts: Record<PrInboxBucket, number> | null
  unfilteredAllCount: number | null
  generation: number
  selectionRevision: number
  saveRevision: number
  pendingSaveCount: number
  restored: boolean
  initialLoadPending: boolean
  filter: PrInboxFilter
  savedFilterId: string | null
  savedFilters: SavedPrInboxFilterDto[]
  rankedRows: RankedInboxRow[]
  repositoryDirectory: Record<string, string>
  lastSyncSummary: PrInboxSyncSummary | null
}

export const EMPTY_PR_INBOX_FILTER: PrInboxFilter = { query: null, includeDrafts: true }
const PR_FACT_REFRESH_ERROR_KEY = 'pr-fact-refresh-error'
const PR_FACT_REFRESH_LISTENER_SUBJECT = 'listener'

type AccountStatusScope = { providerAccountId: string | null; connectionId: string | null }

function accountStatusScope(status: PrInboxAccountStatus): AccountStatusScope {
  return { providerAccountId: status.providerAccountId,
    connectionId: status.providerAccountId === null ? status.connectionId : null }
}

function matchesAccountStatusScope(status: PrInboxAccountStatus, scope: AccountStatusScope): boolean {
  return scope.connectionId === null
    ? status.providerAccountId === scope.providerAccountId
    : status.connectionId === scope.connectionId
}

function statusRefreshMessageKey(scope: AccountStatusScope): string {
  return `pr-inbox-status-refresh:${JSON.stringify([scope.providerAccountId, scope.connectionId])}`
}

function publishFactRefreshFailure(subject: string, outcome: 'syncFailed' | 'targetListingFailed' | 'listener', errorCode?: string): void {
  const failureSubject = JSON.stringify([subject, outcome, errorCode ?? null])
  useMessagesStore().add({ key: `${PR_FACT_REFRESH_ERROR_KEY}:${failureSubject}`,
    identity: { kind: 'pr-fact-refresh', subject: failureSubject },
    failure: { kind: 'pr-fact-refresh', code: errorCode, provider: outcome === 'listener' ? undefined : subject },
    severity: 'error', source: PR_DASHBOARD_COPY.heading, text: PR_DASHBOARD_COPY.syncError }, { toast: false })
}

function publishDashboardEventError(message: string): void {
  useMessagesStore().add({ key: DASHBOARD_PR_EVENT_ERROR_KEY,
    identity: { kind: 'pr-inbox-load', subject: DASHBOARD_PR_EVENT_ERROR_KEY },
    severity: 'error', source: DASHBOARD_PR_COPY.title, text: message })
}

export function prInboxFilterFromDraft(draft: SavedPrViewDraft, includeDrafts: boolean): PrInboxFilter {
  const complete = draft.clauses.filter(clause => savedPrViewClauseToQuery(clause) !== null)
  return { query: savedPrViewDraftToQuery(complete, draft.operator), includeDrafts }
}

export function prInboxDraftFromFilter(filter: PrInboxFilter): SavedPrViewDraft | null {
  if (filter.query === null) return { operator: 'and', clauses: [] }
  const draft = savedPrViewQueryToDraft(filter.query)
  const editable = draft?.clauses.every(clause => PR_INBOX_CLAUSE_FIELDS.some(field => field.id === clause.field))
  return editable === true ? draft : null
}

export function savedViewAccountId(): string | null {
  const accountIds = useProvidersStore().accounts
    .flatMap(account => account.providerAccountId === null ? [] : [account.providerAccountId])
  const currentId = useSavedPrViewsStore().providerAccountId
  return accountIds.find(id => id === currentId) ?? accountIds[0] ?? null
}

function rankedRowKey(row: PrInboxRow): string {
  return JSON.stringify([
    row.providerAccountId,
    row.repositoryRemoteId,
    row.pullRequest.remotePullRequestId,
  ])
}

const lastUsedWrites = new WeakMap<object, Promise<void>>()

export const usePullRequestInboxStore = defineStore('pullRequestInbox', {
  state: (): PullRequestInboxState => ({
    bucket: PR_INBOX_DEFAULT_BUCKET,
    pages: { authored: null, reviewRequested: null },
    dashboardPages: { authored: null, reviewRequested: null },
    dashboardLoading: false,
    dashboardSyncing: false,
    dashboardError: null,
    dashboardSyncError: null,
    dashboardGeneration: 0,
    dashboardAccountKey: null,
    dashboardInitialRefreshKey: null,
    loading: false,
    syncing: false,
    polling: false,
    nextPollAt: PR_INBOX_POLL.immediateAt,
    pollIntervalMs: PR_INBOX_POLL.floorMs,
    error: null,
    errorCode: null,
    statusRefreshError: null,
    unfilteredCounts: null,
    unfilteredAllCount: null,
    generation: 0,
    selectionRevision: 0,
    saveRevision: 0,
    pendingSaveCount: 0,
    restored: false,
    initialLoadPending: true,
    filter: { ...EMPTY_PR_INBOX_FILTER },
    savedFilterId: null,
    savedFilters: [],
    rankedRows: [],
    repositoryDirectory: {},
    lastSyncSummary: null,
  }),
  getters: {
    page(state): PrInboxPage | null {
      return state.bucket === null ? null : state.pages[state.bucket]
    },
    rows(): PrInboxRow[] {
      const seen = new Set<string>()
      const rows = (this.bucket === null
        ? PR_INBOX_BUCKETS.flatMap(bucket => this.pages[bucket]?.items ?? [])
        : this.page?.items ?? []).filter(row => {
        const key = inboxRowIdentity(row)
        if (seen.has(key)) return false
        seen.add(key)
        return true
      })
      const ranked = new Map(this.rankedRows.map((entry) => [rankedRowKey(entry.row), entry]))
      const rankedPositions = rows.map((row, index) => ({ row, index, entry: ranked.get(rankedRowKey(row)) }))
        .filter((candidate): candidate is { row: PrInboxRow; index: number; entry: RankedInboxRow } => candidate.entry !== undefined)
      const ordered = [...rankedPositions].sort((left, right) => right.entry.rankScore - left.entry.rankScore)
      const result = [...rows]
      rankedPositions.forEach((position, index) => { result[position.index] = ordered[index]!.row })
      return result
    },
    dashboardRateLimited(state): Record<PrInboxBucket, boolean> {
      const limited = (bucket: PrInboxBucket) => (state.dashboardPages[bucket]?.accounts ?? [])
        .filter(account => account.bucket === null || account.bucket === bucket)
        .some(isRateLimitedStatus)
      return { authored: limited('authored'), reviewRequested: limited('reviewRequested') }
    },
    accountStatuses(): PrInboxAccountStatus[] {
      const memberships = new Map<string, PrInboxAccountStatus['teamMembership']>(
        this.lastSyncSummary?.accounts.map((status) => [status.connectionId, status.teamMembership] as const) ?? [],
      )
      const statuses = this.bucket === null
        ? PR_INBOX_BUCKETS.flatMap(bucket => this.pages[bucket]?.accounts ?? [])
        : this.page?.accounts ?? []
      const distinct = new Map(statuses.map(status => [JSON.stringify([status.connectionId, status.bucket]), status]))
      return [...distinct.values()].map((status) => ({
        ...status,
        teamMembership: memberships.get(status.connectionId) ?? status.teamMembership,
      }))
    },
    neverSyncedAccounts(): PrInboxAccountStatus[] {
      const seen = new Set<string>()
      return this.accountStatuses.filter((status) => {
        if ((this.bucket !== null && status.bucket !== this.bucket) || status.state.kind !== 'neverSynced' || seen.has(status.connectionId)) return false
        seen.add(status.connectionId)
        return true
      })
    },
    failedAccounts(): PrInboxAccountStatus[] {
      return this.accountStatuses.filter((status) => (this.bucket === null || status.bucket === this.bucket) && status.state.kind === 'failed')
    },
    accountTruncated(): boolean {
      return this.accountStatuses.some((status) => (this.bucket === null || status.bucket === this.bucket) && status.state.kind === 'truncated')
    },
    counts(): Record<PrInboxBucket, number | null> {
      const latest = this.page ?? this.pages.authored ?? this.pages.reviewRequested
      if (latest === null) return { authored: null, reviewRequested: null }
      return { authored: latest.authoredCount, reviewRequested: latest.reviewRequestedCount }
    },
    filterDraft(state): SavedPrViewDraft | null {
      return prInboxDraftFromFilter(state.filter)
    },
    repositoryOptions(state): SavedPrViewRepositoryOption[] {
      return Object.entries(state.repositoryDirectory)
        .map(([id, label]) => ({ id, label }))
        .sort((left, right) => left.label.localeCompare(right.label))
    },
    hiddenCount(): number | null {
      if (this.filter.query === null && this.filter.includeDrafts) return 0
      const allCounts = this.unfilteredCounts
      const filtered = this.counts
      if (allCounts === null || filtered.authored === null || filtered.reviewRequested === null) return null
      if (this.bucket === null) {
        const filteredAllCount = this.pages.authored?.allCount ?? this.pages.reviewRequested?.allCount
        if (this.unfilteredAllCount === null || filteredAllCount === undefined) return null
        return Math.max(0, this.unfilteredAllCount - filteredAllCount)
      }
      const filteredCount = filtered[this.bucket]
      const totalCount = allCounts[this.bucket]
      if (filteredCount === null) return null
      return Math.max(0, totalCount - filteredCount)
    },
  },
  actions: {
    async listenForFactRefresh(current: () => boolean): Promise<() => void> {
      try {
        const stop = await listen<unknown>(PR_FACT_REFRESH_EVENT, event => {
          if (!current() || !isPrFactRefreshEvent(event.payload)) return
          if (event.payload.outcome !== 'succeeded') {
            const errorCode = typeof event.payload.outcome === 'object'
              ? event.payload.outcome.syncFailed.errorCode ?? undefined : undefined
            publishFactRefreshFailure(event.payload.providerAccountId,
              typeof event.payload.outcome === 'object' ? 'syncFailed' : 'targetListingFailed', errorCode)
          } else {
            const messages = useMessagesStore()
            for (const item of messages.items) {
              if (item.identity.kind === 'pr-fact-refresh'
                && item.failure?.provider === event.payload.providerAccountId) messages.dismiss(item.id)
            }
            void this.load()
          }
          const views = useSavedPrViewsStore()
          const dashboard = usePullRequestDashboardStore()
          if (views.providerAccountId === event.payload.providerAccountId) void views.refreshMatchCounts()
          if (dashboard.activeView?.accountId === event.payload.providerAccountId || dashboard.repository !== null) {
            void dashboard.reload()
          }
        })
        useMessagesStore().dismissKey(`${PR_FACT_REFRESH_ERROR_KEY}:${JSON.stringify([PR_FACT_REFRESH_LISTENER_SUBJECT, 'listener', null])}`)
        return stop
      } catch {
        if (current()) publishFactRefreshFailure(PR_FACT_REFRESH_LISTENER_SUBJECT, 'listener')
        return () => {}
      }
    },
    async listenForDashboardChanges(current: () => boolean): Promise<() => void> {
      try {
        return await listen<unknown>(PR_INBOX_CHANGED_EVENT, event => {
          if (!current()) return
          if (!isPrInboxChangedEvent(event.payload)) { this.reportDashboardEventError(DASHBOARD_PR_COPY.invalidEvent); return }
          void this.loadDashboard()
        })
      } catch {
        if (current()) this.reportDashboardEventError(DASHBOARD_PR_COPY.eventsUnavailable)
        return () => {}
      }
    },
    reportDashboardEventError(message: string): void {
      publishDashboardEventError(message)
    },
    async loadDashboard(): Promise<void> {
      const generation = ++this.dashboardGeneration
      this.dashboardLoading = true
      try {
        const pages = await Promise.all(PR_INBOX_BUCKETS.map(bucket =>
          listPullRequestInbox({ bucket, filter: DASHBOARD_PR_FILTER, limit: DASHBOARD_PR_LIMIT })))
        if (generation !== this.dashboardGeneration) return
        this.dashboardPages = { authored: null, reviewRequested: null }
        for (const page of pages) this.dashboardPages[page.bucket] = page
        this.dashboardError = null
        useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load', subject: DASHBOARD_PR_MESSAGE_SUBJECT })
        publishAccountFailures(pages, [this.dashboardPages, this.pages])
      } catch (reason: unknown) {
        if (generation !== this.dashboardGeneration) return
        this.dashboardError = DASHBOARD_PR_COPY.unavailable
        useMessagesStore().add({ key: DASHBOARD_PR_LOAD_ERROR_KEY,
          identity: { kind: 'pr-inbox-load', subject: DASHBOARD_PR_MESSAGE_SUBJECT },
          severity: 'error', source: DASHBOARD_PR_COPY.title,
          text: this.dashboardError, detail: errorMessage(reason, DASHBOARD_PR_COPY.unavailable) })
      } finally {
        if (generation === this.dashboardGeneration) this.dashboardLoading = false
      }
    },
    async initializeDashboard(accountKey: string): Promise<void> {
      if (this.dashboardAccountKey !== accountKey) {
        this.dashboardGeneration += 1
        this.dashboardPages = { authored: null, reviewRequested: null }
        this.dashboardError = null
        this.dashboardSyncError = null
        this.dashboardAccountKey = accountKey
      }
      await this.loadDashboard()
      if (this.dashboardAccountKey !== accountKey) return
      const statuses = Object.values(this.dashboardPages).flatMap(page => page?.accounts ?? [])
      const needsInitialRefresh = statuses.length === 0 || statuses.some(account => account.lastCompleteAt === null
        && account.state.kind !== 'reconnectRequired' && account.state.kind !== 'credentialPending')
      if (this.dashboardError === null && needsInitialRefresh && this.dashboardInitialRefreshKey !== accountKey) {
        if (await this.refreshDashboard() && this.dashboardAccountKey === accountKey) this.dashboardInitialRefreshKey = accountKey
      }
    },
    async refreshDashboard(): Promise<boolean> {
      if (this.dashboardSyncing) return false
      const accountKey = this.dashboardAccountKey
      this.dashboardSyncing = true
      this.dashboardSyncError = null
      let swept = false
      try {
        await sweepPullRequestInbox()
        swept = true
        if (this.dashboardAccountKey === accountKey) {
          this.dashboardSyncError = null
          useMessagesStore().dismissIdentity({ kind: 'pr-inbox-sync', subject: DASHBOARD_PR_MESSAGE_SUBJECT })
        }
      } catch (reason: unknown) {
        if (this.dashboardAccountKey === accountKey) {
          this.dashboardSyncError = DASHBOARD_PR_COPY.refreshFailed
          useMessagesStore().add({ key: DASHBOARD_PR_SYNC_ERROR_KEY,
            identity: { kind: 'pr-inbox-sync', subject: DASHBOARD_PR_MESSAGE_SUBJECT },
            severity: 'error', source: DASHBOARD_PR_COPY.title,
            text: this.dashboardSyncError, detail: errorMessage(reason, DASHBOARD_PR_COPY.refreshFailed) })
        }
      } finally {
        this.dashboardSyncing = false
      }
      await this.loadDashboard()
      return swept && this.dashboardAccountKey === accountKey
    },
    async retryLoad(): Promise<void> {
      await retryCredentialStore(() => this.load())
    },
    async initialize(): Promise<void> {
      try {
        if (!this.restored) await this.restoreLastUsed()
        await this.load()
      } finally {
        this.initialLoadPending = false
      }
    },
    async restoreLastUsed(): Promise<void> {
      const revision = this.selectionRevision
      try {
        const [lastUsed, saved] = await Promise.all([getPrInboxLastUsedFilter(), listSavedPrInboxFilters()])
        this.savedFilters = saved.filters
        if (saved.rejected.length > 0) useMessagesStore().add({ key: 'pr-inbox-rejected-filters',
          identity: { kind: 'pr-inbox-load', subject: 'saved-filters:rejected' },
          severity: 'warning', source: PR_INBOX_COPY.tabs,
          text: PR_INBOX_COPY.rejectedFilters(saved.rejected.length) })
        else useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load', subject: 'saved-filters:rejected' })
        if (lastUsed !== null && revision === this.selectionRevision) {
          this.bucket = lastUsed.bucket
          this.filter = lastUsed.filter
          this.savedFilterId = saved.filters.some((entry) => entry.id === lastUsed.savedFilterId) ? lastUsed.savedFilterId : null
        }
        this.restored = true
      } catch {
        this.error = PR_INBOX_COPY.operationFailed
      }
    },
    rememberRepositories(pages: readonly PrInboxPage[]): void {
      for (const row of pages.flatMap(page => page.items)) {
        this.repositoryDirectory[row.pullRequest.providerRepositoryId] = row.repositoryFullPath
      }
    },
    async load(): Promise<void> {
      const generation = ++this.generation
      const bucket = this.bucket
      const buckets = bucket === null ? PR_INBOX_BUCKETS : [bucket]
      const filter = this.filter
      this.loading = true
      this.errorCode = null
      this.pages = { authored: null, reviewRequested: null }
      this.rankedRows = []
      this.unfilteredCounts = null
      this.unfilteredAllCount = null
      try {
        const pages = await Promise.all(buckets.map(selected =>
          listPullRequestInbox({ bucket: selected, filter, limit: PR_INBOX_LIST_LIMIT })))
        if (generation !== this.generation) return
        for (const page of pages) this.pages[page.bucket] = page
        this.rememberRepositories(pages)
        publishAccountFailures(pages, [this.pages, this.dashboardPages])
        for (const page of pages) {
          if (page.truncated) useMessagesStore().add({
            key: `pr-inbox-truncated:${page.bucket}`,
            identity: { kind: 'pr-inbox-load', subject: `${page.bucket}:truncated` },
            severity: 'warning', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.truncated })
          else useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load', subject: `${page.bucket}:truncated` })
        }
        this.error = null
        this.errorCode = null
        useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load', subject: bucket ?? 'all' },
          { kind: 'pr-inbox-load', provider: 'inbox' })
        const page = pages[0]!
        if (this.filter.query === null && this.filter.includeDrafts) {
          this.unfilteredCounts = { authored: page.authoredCount, reviewRequested: page.reviewRequestedCount }
          if (bucket === null && pages.every(candidate => !candidate.truncated)) this.unfilteredAllCount = this.rows.length
        } else if (bucket === null) {
          try {
            const unfilteredPages = await Promise.all(PR_INBOX_BUCKETS.map(selected =>
              listPullRequestInbox({ bucket: selected, filter: EMPTY_PR_INBOX_FILTER, limit: PR_INBOX_LIST_LIMIT })))
            if (generation !== this.generation) return
            this.rememberRepositories(unfilteredPages)
            const unfilteredPage = unfilteredPages[0]!
            this.unfilteredCounts = { authored: unfilteredPage.authoredCount, reviewRequested: unfilteredPage.reviewRequestedCount }
            this.unfilteredAllCount = unfilteredPage.allCount
            useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load',
              subject: JSON.stringify([PR_INBOX_COUNT_ERROR_TOAST_KEY, bucket, filter]) })
          } catch {
            if (generation === this.generation) {
              useMessagesStore().add({ key: PR_INBOX_COUNT_ERROR_TOAST_KEY,
                identity: { kind: 'pr-inbox-load',
                  subject: JSON.stringify([PR_INBOX_COUNT_ERROR_TOAST_KEY, bucket, filter]) },
                severity: 'error', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.operationFailed })
            }
          }
        } else {
          try {
            const unfiltered = await listPullRequestInbox({
              bucket: page.bucket,
              filter: EMPTY_PR_INBOX_FILTER,
              limit: PR_INBOX_COUNT_ONLY_LIMIT,
            })
            if (generation !== this.generation) return
            this.unfilteredCounts = { authored: unfiltered.authoredCount, reviewRequested: unfiltered.reviewRequestedCount }
            useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load',
              subject: JSON.stringify([PR_INBOX_COUNT_ERROR_TOAST_KEY, bucket, filter]) })
          } catch {
            if (generation === this.generation) {
              useMessagesStore().add({ key: PR_INBOX_COUNT_ERROR_TOAST_KEY,
                identity: { kind: 'pr-inbox-load',
                  subject: JSON.stringify([PR_INBOX_COUNT_ERROR_TOAST_KEY, bucket, filter]) },
                severity: 'error', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.operationFailed })
            }
          }
        }
        try {
          const ranking = await rankPullRequestInbox()
          if (generation !== this.generation || bucket !== this.bucket) return
          this.rankedRows = ranking.rows
          useMessagesStore().dismissIdentity({ kind: 'pr-inbox-ranking', subject: bucket ?? 'all' })
        } catch {
          if (generation === this.generation && bucket === this.bucket) {
            this.rankedRows = []
            useMessagesStore().add({ key: 'pr-inbox-ranking', identity: { kind: 'pr-inbox-ranking', subject: bucket ?? 'all' },
              severity: 'error', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.operationFailed })
          }
        }
      } catch (reason: unknown) {
        if (generation === this.generation) {
          const code = ipcErrorCode(reason)
          if (isCredentialPending(code)) {
            this.error = null
            this.errorCode = code ?? null
            return
          }
          const cause = credentialCauseForCode(code)
          const message = cause !== null ? cause.text
            : reason instanceof PullRequestInboxApiError && reason.ipcError.code === 'validation'
              ? PR_INBOX_COPY.invalidPayload : PR_INBOX_COPY.operationFailed
          this.error = message
          this.errorCode = code ?? null
          useMessagesStore().add({ key: PR_INBOX_LOAD_ERROR_TOAST_KEY,
            identity: { kind: 'pr-inbox-load', subject: bucket ?? 'all' },
            failure: { kind: 'pr-inbox-load', code, provider: 'inbox' },
            severity: 'error', source: PR_INBOX_COPY.tabs, text: message,
            action: {
              label: cause !== null ? cause.label
                : code === CREDENTIAL_STORE_UNAVAILABLE_CODE ? CREDENTIAL_STORE_COPY.retryAccounts : PR_INBOX_COPY.refresh,
              identity: PR_INBOX_LOAD_ERROR_TOAST_KEY,
              run: async () => { await this.retryLoad() },
            } })
        }
      } finally {
        if (generation === this.generation) this.loading = false
      }
    },
    async refreshPolledAccountStatuses(): Promise<void> {
      const generation = this.generation
      const bucket = this.bucket
      const filter = this.filter
      const knownScopes = new Map(this.accountStatuses.map(status => [status.connectionId, accountStatusScope(status)]))
      const discovered = await this.refreshAccountStatuses(undefined, false, knownScopes.size === 0)
      if (generation !== this.generation || bucket !== this.bucket || filter !== this.filter) return
      const scopes = new Map(this.accountStatuses.map(status => [status.connectionId, accountStatusScope(status)]))
      await Promise.all([...(discovered ? scopes : knownScopes).values()].map(scope => this.refreshAccountStatuses(scope)))
    },
    async refreshAccountStatuses(scope?: AccountStatusScope, publishAccountStates = true,
      publishRequestFailures = true): Promise<boolean> {
      const generation = this.generation
      const bucket = this.bucket
      const filter = this.filter
      const buckets = bucket === null ? PR_INBOX_BUCKETS : [bucket]
      if (buckets.some(selected => this.pages[selected] === null)) return false
      const scopes = scope === undefined
        ? [{ providerAccountId: null, connectionId: null }] : [scope]
      const requests = buckets.flatMap(selected => scopes.map(accountScope => ({ bucket: selected, scope: accountScope })))
      const outcomes = await Promise.all(requests.map(async request => {
        try {
          const parameters = { bucket: request.bucket, filter, limit: PR_INBOX_COUNT_ONLY_LIMIT,
            providerAccountId: request.scope.providerAccountId, connectionId: request.scope.connectionId }
          return { ...request, page: await listPullRequestInbox(parameters), reason: null }
        } catch (reason: unknown) {
          return { ...request, page: null, reason }
        }
      }))
      if (generation !== this.generation || bucket !== this.bucket || filter !== this.filter) return false
      const previousPages = this.pages
      const nextPages = { ...previousPages }
      const succeeded: PrInboxPage[] = []
      const messages = useMessagesStore()
      const failedScopes = new Map<string, { reason: unknown }>()
      for (const outcome of outcomes) {
        if (outcome.page !== null) {
          const current = nextPages[outcome.bucket]
          if (current === null) return false
          const unscoped = outcome.scope.providerAccountId === null && outcome.scope.connectionId === null
          const refreshedAccounts = unscoped
            ? outcome.page.accounts
            : outcome.page.accounts.filter(status => matchesAccountStatusScope(status, outcome.scope))
          nextPages[outcome.bucket] = { ...current, accounts: unscoped
            ? refreshedAccounts : [
              ...current.accounts.filter(status => !matchesAccountStatusScope(status, outcome.scope)),
              ...refreshedAccounts,
            ] }
          succeeded.push({ ...outcome.page, accounts: refreshedAccounts })
          continue
        }
        if (isNonFailureOperation(outcome.reason)) continue
        const key = statusRefreshMessageKey(outcome.scope)
        if (!failedScopes.has(key)) failedScopes.set(key, { reason: outcome.reason })
      }
      const attemptedScopes = new Map(requests.map(request => [statusRefreshMessageKey(request.scope), request.scope]))
      for (const [key, attemptedScope] of attemptedScopes) {
        const failure = failedScopes.get(key)
        if (failure === undefined) {
          messages.dismissKey(key)
          continue
        }
        if (!publishRequestFailures) continue
        const message = failure.reason instanceof PullRequestInboxApiError && failure.reason.ipcError.code === 'validation'
          ? PR_INBOX_COPY.invalidPayload : PR_INBOX_COPY.operationFailed
        messages.add({ key,
          identity: { kind: 'pr-inbox-status-refresh', subject: key },
          failure: { kind: 'pr-inbox-status-refresh', provider: attemptedScope.providerAccountId },
          severity: 'error', source: PR_INBOX_COPY.tabs, text: message,
          action: { label: PR_INBOX_COPY.refresh, identity: key,
            disabled: () => this.bucket !== bucket || this.filter !== filter,
            run: async () => { await this.refreshAccountStatuses(attemptedScope) } } },
        { toast: false })
      }
      this.pages = nextPages
      const activeAccounts = PR_INBOX_BUCKETS.flatMap(selected => nextPages[selected]?.accounts ?? [])
      const activeSubjects = new Set(activeAccounts.map(status => prInboxAccountMessageKey(status.connectionId, status.bucket)))
      const activeFailureSubjects = new Set(activeAccounts.filter(status => status.state.kind === 'failed')
        .map(status => prInboxAccountFailureMessageKey(status.connectionId, status.bucket)))
      const activeStatusScopes = new Set(activeAccounts.map(status => statusRefreshMessageKey(accountStatusScope(status))))
      const activeConnections = new Set(activeAccounts.map(status => status.connectionId))
      for (const status of PR_INBOX_BUCKETS.flatMap(selected => previousPages[selected]?.accounts ?? [])) {
        const statusKey = statusRefreshMessageKey(accountStatusScope(status))
        if (!activeStatusScopes.has(statusKey) && !failedScopes.has(statusKey)) messages.dismissKey(statusKey)
        const subject = prInboxAccountMessageKey(status.connectionId, status.bucket)
        if (!activeSubjects.has(subject)) {
          messages.dismissKey(subject)
          const teamSubject = `${subject}:team-membership`
          messages.dismissKey(teamSubject)
        }
        const failureSubject = prInboxAccountFailureMessageKey(status.connectionId, status.bucket)
        if (!activeFailureSubjects.has(failureSubject)) messages.dismissKey(failureSubject)
        if (!activeConnections.has(status.connectionId)) messages.dismissKey(prInboxAccountRateLimitMessageKey(status.connectionId))
      }
      if (publishAccountStates) publishAccountFailures(succeeded, [this.pages, this.dashboardPages])
      const currentFailureKeys = new Set([statusRefreshMessageKey({ providerAccountId: null, connectionId: null }),
        ...activeStatusScopes, ...failedScopes.keys()])
      this.statusRefreshError = messages.items.find(item => item.identity.kind === 'pr-inbox-status-refresh'
        && currentFailureKeys.has(item.key))?.text ?? null
      return outcomes.every(outcome => outcome.page !== null)
    },
    async sweep(): Promise<void> {
      if (this.syncing) return
      this.syncing = true
      this.lastSyncSummary = null
      try {
        this.lastSyncSummary = await sweepPullRequestInbox()
        useMessagesStore().dismissIdentity({ kind: 'pr-inbox-sync', subject: 'all' })
      } catch {
        useMessagesStore().add({ key: PR_INBOX_SYNC_ERROR_TOAST_KEY,
          identity: { kind: 'pr-inbox-sync', subject: 'all' },
          severity: 'error', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.syncFailed(PR_INBOX_COPY.operationFailed) })
      } finally {
        this.syncing = false
      }
      await this.load()
      if (this.lastSyncSummary?.changed) {
        const views = useSavedPrViewsStore()
        const dashboard = usePullRequestDashboardStore()
        const updates: Promise<void>[] = []
        if (views.providerAccountId !== null) updates.push(views.refreshMatchCounts())
        if (dashboard.activeView !== null || dashboard.repository !== null) updates.push(dashboard.reload())
        await Promise.all(updates)
      }
    },
    async selectBucket(bucket: PrInboxBucket | null): Promise<void> {
      if (bucket === this.bucket) return
      this.selectionRevision += 1
      this.bucket = bucket
      await Promise.all([this.load(), this.rememberFilter()])
    },
    async selectDashboardBucket(bucket: PrInboxBucket | null): Promise<void> {
      this.selectionRevision += 1
      this.restored = true
      this.bucket = bucket
      this.filter = { ...EMPTY_PR_INBOX_FILTER }
      this.savedFilterId = null
      await Promise.all([this.load(), this.rememberFilter()])
    },
    async applyFilter(filter: PrInboxFilter, savedFilterId: string | null = null): Promise<void> {
      this.selectionRevision += 1
      this.filter = filter
      this.savedFilterId = savedFilterId
      await Promise.all([this.load(), this.rememberFilter()])
    },
    async selectSavedFilter(id: string | null): Promise<void> {
      if (id === null) { await this.applyFilter(this.filter); return }
      const saved = this.savedFilters.find((entry) => entry.id === id)
      if (saved === undefined) {
        this.error = PR_INBOX_COPY.operationFailed
        useMessagesStore().add({ key: PR_INBOX_SELECT_FILTER_ERROR_KEY,
          identity: { kind: 'pr-inbox-load', subject: JSON.stringify([PR_INBOX_SELECT_FILTER_ERROR_KEY, id]) },
          severity: 'error', source: PR_INBOX_COPY.tabs, text: this.error })
        return
      }
      await this.applyFilter(saved.filter, saved.id)
      useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load',
        subject: JSON.stringify([PR_INBOX_SELECT_FILTER_ERROR_KEY, id]) })
    },
    async saveFilter(name: string): Promise<void> {
      const trimmed = name.trim()
      if (trimmed.length === 0) return
      const existing = this.savedFilters.find((entry) => entry.id === this.savedFilterId && entry.name === trimmed)
      const sortOrder = existing?.sortOrder ?? this.savedFilters.reduce(
        (highest, entry) => Math.max(highest, entry.sortOrder + PR_INBOX_SORT_ORDER_STEP), PR_INBOX_FIRST_SORT_ORDER,
      )
      const selectionRevision = this.selectionRevision
      const saveRevision = ++this.saveRevision
      this.pendingSaveCount += 1
      try {
        const saved = await upsertSavedPrInboxFilter({ id: existing?.id ?? null, name: trimmed, filter: this.filter, sortOrder })
        if (selectionRevision !== this.selectionRevision || saveRevision !== this.saveRevision) return
        this.savedFilters = [...this.savedFilters.filter((entry) => entry.id !== saved.id), saved]
          .sort((left, right) => left.sortOrder - right.sortOrder)
        this.savedFilterId = saved.id
        this.error = null
        useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load',
          subject: JSON.stringify([PR_INBOX_SAVE_FILTER_ERROR_TOAST_KEY, existing?.id ?? trimmed]) })
        await this.rememberFilter()
      } catch {
        if (selectionRevision === this.selectionRevision && saveRevision === this.saveRevision) {
          this.error = PR_INBOX_COPY.operationFailed
        }
        useMessagesStore().add({ key: PR_INBOX_SAVE_FILTER_ERROR_TOAST_KEY,
          identity: { kind: 'pr-inbox-load',
            subject: JSON.stringify([PR_INBOX_SAVE_FILTER_ERROR_TOAST_KEY, existing?.id ?? trimmed]) },
          severity: 'error', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.saveFilterFailed })
      } finally {
        this.pendingSaveCount -= 1
      }
    },
    async saveFilterAsSavedView(name: string): Promise<boolean> {
      const trimmed = name.trim()
      const query = this.filter.query
      const accountId = savedViewAccountId()
      if (trimmed.length === 0 || query === null || accountId === null) return false
      const views = useSavedPrViewsStore()
      views.setAccount(accountId)
      if (!await views.load()) return false
      return views.save({ id: null, name: trimmed, filter: query, sortOrder: views.nextSortOrder })
    },
    async deleteFilter(id: string): Promise<void> {
      try {
        await deleteSavedPrInboxFilter(id)
        useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load',
          subject: JSON.stringify([PR_INBOX_DELETE_FILTER_ERROR_TOAST_KEY, id]) })
        this.savedFilters = this.savedFilters.filter((entry) => entry.id !== id)
        if (this.savedFilterId === id) {
          this.savedFilterId = null
          await this.rememberFilter()
        }
      } catch {
        this.error = PR_INBOX_COPY.operationFailed
        useMessagesStore().add({ key: PR_INBOX_DELETE_FILTER_ERROR_TOAST_KEY,
          identity: { kind: 'pr-inbox-load',
            subject: JSON.stringify([PR_INBOX_DELETE_FILTER_ERROR_TOAST_KEY, id]) },
          severity: 'error', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.deleteFilterFailed })
      }
    },
    rememberFilter(): Promise<void> {
      if (this.bucket === null) return Promise.resolve()
      const lastUsed = {
        bucket: this.bucket, filter: this.filter, savedFilterId: this.savedFilterId, updatedAt: PR_INBOX_SERVER_STAMPED_AT,
      }
      const write = (lastUsedWrites.get(toRaw(this)) ?? Promise.resolve()).then(async () => {
        try {
          await setPrInboxLastUsedFilter(lastUsed)
          useMessagesStore().dismissIdentity({ kind: 'pr-inbox-load',
            subject: JSON.stringify([PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY, lastUsed]) })
        } catch {
          this.error = PR_INBOX_COPY.operationFailed
          useMessagesStore().add({ key: PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY,
            identity: { kind: 'pr-inbox-load',
              subject: JSON.stringify([PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY, lastUsed]) },
            severity: 'error', source: PR_INBOX_COPY.tabs, text: PR_INBOX_COPY.lastUsedFilterFailed })
        }
      })
      lastUsedWrites.set(toRaw(this), write)
      return write
    },
    openRow(row: PrInboxRow): void {
      const shell = useShellStore()
      useWorkspaceStore().openReviewTab({
        connectionId: row.connectionId,
        remoteId: row.repositoryRemoteId,
        fullPath: row.repositoryFullPath,
        number: row.pullRequest.number,
      }, `#${row.pullRequest.number} ${row.pullRequest.title}`)
      shell.navigate({ view: 'review', surface: shell.repositorySurface })
    },
  },
})
