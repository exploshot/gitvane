import { defineStore } from 'pinia'
import { toRaw } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import {
  getPrInboxLastUsedFilter,
  listPullRequestInbox,
  listSavedPrInboxFilters,
  deleteSavedPrInboxFilter,
  setPrInboxLastUsedFilter,
  sweepPullRequestInbox,
  upsertSavedPrInboxFilter,
  PR_INBOX_LIST_LIMIT,
} from '@/api/pullRequestInbox'
import { rankPullRequestInbox } from '@/api/reviewAnalysis'
import { savedPrViewDraftToQuery, savedPrViewQueryToDraft } from '@/composables/savedPrViewFilter'
import {
  PR_INBOX_COPY,
  PR_INBOX_COUNT_ONLY_LIMIT,
  PR_INBOX_COUNT_ERROR_TOAST_KEY,
  PR_INBOX_DEFAULT_BUCKET,
  PR_INBOX_FIRST_SORT_ORDER,
  PR_INBOX_LOAD_ERROR_TOAST_KEY,
  PR_INBOX_POLL,
  PR_INBOX_SERVER_STAMPED_AT,
  PR_INBOX_SORT_ORDER_STEP,
} from '@/constants/pullRequestInbox'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'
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

export interface PrInboxFilterFields {
  title: string
  repository: string
}

interface PullRequestInboxState {
  bucket: PrInboxBucket
  pages: Record<PrInboxBucket, PrInboxPage | null>
  loading: boolean
  syncing: boolean
  polling: boolean
  nextPollAt: number
  error: string | null
  syncError: string | null
  unfilteredCounts: Record<PrInboxBucket, number> | null
  generation: number
  selectionRevision: number
  saveRevision: number
  pendingSaveCount: number
  restored: boolean
  filter: PrInboxFilter
  savedFilterId: string | null
  savedFilters: SavedPrInboxFilterDto[]
  rejectedFilterCount: number
  rankedRows: RankedInboxRow[]
  rankingError: string | null
  lastSyncSummary: PrInboxSyncSummary | null
}

export const EMPTY_PR_INBOX_FILTER: PrInboxFilter = { query: null, includeDrafts: true }

export function prInboxFilterFromFields(fields: PrInboxFilterFields, includeDrafts: boolean): PrInboxFilter {
  const clauses = [
    { field: 'titleContains' as const, value: fields.title },
    { field: 'repoPattern' as const, value: fields.repository },
  ].filter((clause) => clause.value.trim().length > 0)
  return { query: savedPrViewDraftToQuery(clauses), includeDrafts }
}

export function prInboxFieldsFromFilter(filter: PrInboxFilter): PrInboxFilterFields | null {
  if (filter.query === null) return { title: '', repository: '' }
  const draft = savedPrViewQueryToDraft(filter.query)
  if (draft === null) return null
  const title = draft.filter((clause) => clause.field === 'titleContains')
  const repository = draft.filter((clause) => clause.field === 'repoPattern')
  if (title.length > 1 || repository.length > 1 || title.length + repository.length !== draft.length) return null
  return { title: title.at(0)?.value ?? '', repository: repository.at(0)?.value ?? '' }
}

function rowKey(row: PrInboxRow): string {
  return JSON.stringify([row.repositoryRemoteId, row.repositoryFullPath, row.pullRequest.number])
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
    loading: false,
    syncing: false,
    polling: false,
    nextPollAt: PR_INBOX_POLL.immediateAt,
    error: null,
    syncError: null,
    unfilteredCounts: null,
    generation: 0,
    selectionRevision: 0,
    saveRevision: 0,
    pendingSaveCount: 0,
    restored: false,
    filter: { ...EMPTY_PR_INBOX_FILTER },
    savedFilterId: null,
    savedFilters: [],
    rejectedFilterCount: 0,
    rankedRows: [],
    rankingError: null,
    lastSyncSummary: null,
  }),
  getters: {
    page(state): PrInboxPage | null {
      return state.pages[state.bucket]
    },
    rows(): PrInboxRow[] {
      const seen = new Set<string>()
      const rows = (this.page?.items ?? []).filter((row) => {
        const key = rowKey(row)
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
    accountStatuses(): PrInboxAccountStatus[] {
      const memberships = new Map<string, PrInboxAccountStatus['teamMembership']>(
        this.lastSyncSummary?.accounts.map((status) => [status.connectionId, status.teamMembership] as const) ?? [],
      )
      return (this.page?.accounts ?? []).map((status) => ({
        ...status,
        teamMembership: memberships.get(status.connectionId) ?? status.teamMembership,
      }))
    },
    reconnectAccounts(): PrInboxAccountStatus[] {
      const seen = new Set<string>()
      return this.accountStatuses.filter((status) => {
        if (status.state.kind !== 'reconnectRequired' || seen.has(status.connectionId)) return false
        seen.add(status.connectionId)
        return true
      })
    },
    neverSyncedAccounts(): PrInboxAccountStatus[] {
      const seen = new Set<string>()
      return this.accountStatuses.filter((status) => {
        if (status.bucket !== this.bucket || status.state.kind !== 'neverSynced' || seen.has(status.connectionId)) return false
        seen.add(status.connectionId)
        return true
      })
    },
    failedAccounts(): PrInboxAccountStatus[] {
      return this.accountStatuses.filter((status) => status.bucket === this.bucket && status.state.kind === 'failed')
    },
    accountTruncated(): boolean {
      return this.accountStatuses.some((status) => status.bucket === this.bucket && status.state.kind === 'truncated')
    },
    rankingForRow(): (row: PrInboxRow) => RankedInboxRow | null {
      const rankings = new Map(this.rankedRows.map((entry) => [rankedRowKey(entry.row), entry]))
      return (row: PrInboxRow) => rankings.get(rankedRowKey(row)) ?? null
    },
    counts(): Record<PrInboxBucket, number | null> {
      const latest = this.page ?? this.pages.authored ?? this.pages.reviewRequested
      if (latest === null) return { authored: null, reviewRequested: null }
      const counts = { authored: latest.authoredCount, reviewRequested: latest.reviewRequestedCount }
      if (this.page !== null && !this.page.truncated) counts[this.bucket] = this.rows.length
      return counts
    },
    filterFields(state): PrInboxFilterFields | null {
      return prInboxFieldsFromFilter(state.filter)
    },
    hiddenCount(): number | null {
      const page = this.page
      const allCounts = this.unfilteredCounts
      if (page === null || allCounts === null) return null
      const filteredCount = this.bucket === 'authored' ? page.authoredCount : page.reviewRequestedCount
      const totalCount = allCounts[this.bucket]
      return Math.max(0, totalCount - filteredCount)
    },
  },
  actions: {
    async initialize(): Promise<void> {
      if (!this.restored) await this.restoreLastUsed()
      await this.load()
    },
    async restoreLastUsed(): Promise<void> {
      const revision = this.selectionRevision
      try {
        const [lastUsed, saved] = await Promise.all([getPrInboxLastUsedFilter(), listSavedPrInboxFilters()])
        this.savedFilters = saved.filters
        this.rejectedFilterCount = saved.rejected.length
        if (lastUsed !== null && revision === this.selectionRevision) {
          this.bucket = lastUsed.bucket
          this.filter = lastUsed.filter
          this.savedFilterId = saved.filters.some((entry) => entry.id === lastUsed.savedFilterId) ? lastUsed.savedFilterId : null
        }
        this.restored = true
      } catch (reason: unknown) {
        this.error = errorMessage(reason, PR_INBOX_COPY.operationFailed)
      }
    },
    async load(): Promise<void> {
      const generation = ++this.generation
      const bucket = this.bucket
      const filter = this.filter
      this.loading = true
      this.pages = { authored: null, reviewRequested: null }
      this.unfilteredCounts = null
      useToastStore().remove(PR_INBOX_COUNT_ERROR_TOAST_KEY)
      useToastStore().remove(PR_INBOX_LOAD_ERROR_TOAST_KEY)
      try {
        const page = await listPullRequestInbox({ bucket, filter, limit: PR_INBOX_LIST_LIMIT })
        if (generation !== this.generation) return
        this.pages[bucket] = page
        this.error = null
        if (this.filter.query === null && this.filter.includeDrafts) {
          this.unfilteredCounts = { authored: page.authoredCount, reviewRequested: page.reviewRequestedCount }
        } else {
          try {
            const unfiltered = await listPullRequestInbox({
              bucket,
              filter: EMPTY_PR_INBOX_FILTER,
              limit: PR_INBOX_COUNT_ONLY_LIMIT,
            })
            if (generation !== this.generation) return
            this.unfilteredCounts = { authored: unfiltered.authoredCount, reviewRequested: unfiltered.reviewRequestedCount }
          } catch {
            if (generation === this.generation) {
              useToastStore().show({
                key: PR_INBOX_COUNT_ERROR_TOAST_KEY,
                kind: 'error',
                message: PR_INBOX_COPY.operationFailed,
              })
            }
          }
        }
        try {
          const ranking = await rankPullRequestInbox()
          if (generation !== this.generation || bucket !== this.bucket) return
          this.rankedRows = ranking.rows
          this.rankingError = null
        } catch (reason: unknown) {
          if (generation === this.generation && bucket === this.bucket) this.rankingError = errorMessage(reason, PR_INBOX_COPY.operationFailed)
        }
      } catch (reason: unknown) {
        if (generation === this.generation) {
          const message = errorMessage(reason, PR_INBOX_COPY.operationFailed)
          this.error = message
          if (filter.query === null && filter.includeDrafts) {
            useToastStore().show({ key: PR_INBOX_LOAD_ERROR_TOAST_KEY, kind: 'error', message })
          }
        }
      } finally {
        if (generation === this.generation) this.loading = false
      }
    },
    async sweep(): Promise<void> {
      if (this.syncing) return
      this.syncing = true
      this.syncError = null
      this.lastSyncSummary = null
      try {
        this.lastSyncSummary = await sweepPullRequestInbox()
      } catch (reason: unknown) {
        this.syncError = errorMessage(reason, PR_INBOX_COPY.operationFailed)
      } finally {
        this.syncing = false
      }
      await this.load()
    },
    async selectBucket(bucket: PrInboxBucket): Promise<void> {
      if (bucket === this.bucket) return
      this.selectionRevision += 1
      this.bucket = bucket
      await Promise.all([this.load(), this.rememberFilter()])
    },
    async selectDashboardBucket(bucket: PrInboxBucket | null): Promise<void> {
      this.selectionRevision += 1
      if (bucket !== null) this.bucket = bucket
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
      if (saved === undefined) { this.error = PR_INBOX_COPY.operationFailed; return }
      await this.applyFilter(saved.filter, saved.id)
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
        await this.rememberFilter()
      } catch (reason: unknown) {
        if (selectionRevision === this.selectionRevision && saveRevision === this.saveRevision) {
          this.error = errorMessage(reason, PR_INBOX_COPY.operationFailed)
        }
      } finally {
        this.pendingSaveCount -= 1
      }
    },
    async deleteFilter(id: string): Promise<void> {
      try {
        await deleteSavedPrInboxFilter(id)
        this.savedFilters = this.savedFilters.filter((entry) => entry.id !== id)
        if (this.savedFilterId === id) {
          this.savedFilterId = null
          await this.rememberFilter()
        }
      } catch (reason: unknown) {
        this.error = errorMessage(reason, PR_INBOX_COPY.operationFailed)
      }
    },
    rememberFilter(): Promise<void> {
      const lastUsed = {
        bucket: this.bucket, filter: this.filter, savedFilterId: this.savedFilterId, updatedAt: PR_INBOX_SERVER_STAMPED_AT,
      }
      const write = (lastUsedWrites.get(toRaw(this)) ?? Promise.resolve()).then(async () => {
        try {
          await setPrInboxLastUsedFilter(lastUsed)
        } catch (reason: unknown) {
          this.error = errorMessage(reason, PR_INBOX_COPY.operationFailed)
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
