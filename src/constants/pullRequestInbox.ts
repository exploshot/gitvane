import type { PrInboxBucket, PrInboxProviderFailure, PrInboxStaleReason } from '@/types/generated/bindings'
import { PR_INBOX_CONSTANTS } from '@/types/generated/bindings'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { CREDENTIAL_STORE_COPY } from '@/constants/credentialStore'
import { PROVIDER_POLL } from '@/constants/providerPoll'
import type { IconName } from '@/constants/shell'
import { SAVED_PR_VIEW_CLAUSE_FIELDS } from '@/constants/savedPrViews'
import type { SavedPrViewClauseField } from '@/constants/savedPrViews'
import { pluralize } from '@/utils/pluralize'

const PR_INBOX_CLAUSE_FIELD_IDS: readonly SavedPrViewClauseField[] = [
  'repositories', 'label', 'ciStatus', 'state', 'author', 'reviewRequested', 'titleContains', 'repoPattern',
]
export const PR_INBOX_CLAUSE_FIELDS = SAVED_PR_VIEW_CLAUSE_FIELDS.filter(field => PR_INBOX_CLAUSE_FIELD_IDS.includes(field.id))

export const PR_INBOX_CHANGED_EVENT = PR_INBOX_CONSTANTS.changedEvent
export const PR_INBOX_LIST_LIMIT = PR_INBOX_CONSTANTS.listLimit
export const PR_INBOX_COUNT_ONLY_LIMIT = 1
export const PR_INBOX_ROW_HEIGHT_PX = 60
export const PR_INBOX_OVERSCAN_ROWS = 6
export const PR_INBOX_FILTER_NAME_MAX_LENGTH = 120
export const PR_INBOX_FAILURE_CODE_MAX_LENGTH = 64
export const PR_INBOX_FAILURE_MESSAGE_MAX_LENGTH = 240
export const PR_INBOX_HTTP_STATUS_MIN = 100
export const PR_INBOX_HTTP_STATUS_MAX = 599
export const PR_INBOX_FAILURE_CODE_PATTERN = /^[a-z0-9_]+$/
export const PR_INBOX_SERVER_STAMPED_AT = 0
export const PR_INBOX_FIRST_SORT_ORDER = 0
export const PR_INBOX_SORT_ORDER_STEP = 1
export const PR_INBOX_DEFAULT_BUCKET: PrInboxBucket = 'authored'
export const PR_INBOX_COUNT_ERROR_TOAST_KEY = 'pr-inbox-hidden-count'
export const PR_INBOX_LOAD_ERROR_TOAST_KEY = 'pr-inbox-load'
export const PR_INBOX_SYNC_ERROR_TOAST_KEY = 'pr-inbox-sync'
export const PR_INBOX_SAVE_FILTER_ERROR_TOAST_KEY = 'pr-inbox-save-filter'
export const PR_INBOX_SELECT_FILTER_ERROR_KEY = 'pr-inbox-select-filter'
export const PR_INBOX_DELETE_FILTER_ERROR_TOAST_KEY = 'pr-inbox-delete-filter'
export const PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY = 'pr-inbox-last-used-filter'
export const PR_INBOX_STATUS_REFRESH_ERROR_KEY = 'pr-inbox-status-refresh'
export const PR_INBOX_BUCKETS: readonly PrInboxBucket[] = ['authored', 'reviewRequested']
export const PR_INBOX_CI_FAILURE_STATES = new Set(['failure', 'failed', 'error'])

export const PR_INBOX_POLL = {
  immediateAt: 0,
  minimumDelayMs: 0,
  floorMs: PROVIDER_POLL.floorMs,
  backoffMs: PROVIDER_POLL.backoffMs,
} as const

export const PR_INBOX_BUCKET_COPY: Record<PrInboxBucket, string> = {
  authored: 'My pull requests',
  reviewRequested: 'Needs my review',
}

export const PR_INBOX_STALE_REASON_COPY: Record<Extract<PrInboxStaleReason, string>, string> = {
  refreshStalled: 'sync stalled, retry needed',
  authentication: 'sign in again to refresh',
  offline: 'provider unreachable',
  invalidPage: 'provider returned an invalid page',
  pageCap: 'sync stopped at the page cap',
}

export const PR_INBOX_RATE_LIMIT_FALLBACK_PROVIDER = 'Provider'
export const PR_INBOX_RATE_LIMIT_PROVIDER_LABELS: Readonly<Record<string, string>> = {
  gitHub: 'GitHub',
  gitLab: 'GitLab',
}
export const PR_INBOX_RATE_LIMIT_COPY = {
  resumesAt: (provider: string, time: string) => `${provider} rate limit reached; refreshing resumes at ${time}`,
  resumesLater: (provider: string) => `${provider} rate limit reached; refreshing resumes automatically`,
  clock: (resetAtSeconds: number) => new Date(resetAtSeconds * 1000)
    .toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }),
} as const

export function rateLimitProviderLabel(kind: string | undefined): string {
  return kind === undefined
    ? PR_INBOX_RATE_LIMIT_FALLBACK_PROVIDER
    : PR_INBOX_RATE_LIMIT_PROVIDER_LABELS[kind] ?? PR_INBOX_RATE_LIMIT_FALLBACK_PROVIDER
}

export function rateLimitFailureCopy(provider: string, resetAtSeconds: number | null): string {
  return resetAtSeconds === null
    ? PR_INBOX_RATE_LIMIT_COPY.resumesLater(provider)
    : PR_INBOX_RATE_LIMIT_COPY.resumesAt(provider, PR_INBOX_RATE_LIMIT_COPY.clock(resetAtSeconds))
}

export function providerFailureCopy(failure: PrInboxProviderFailure): string {
  return failure.statusCode === null
    ? `sync failed (${failure.code}): ${failure.message}`
    : `sync failed (${failure.code}, HTTP ${failure.statusCode}): ${failure.message}`
}

export const PR_INBOX_CREDENTIAL_TASK_IDENTITY = 'pull-request-inbox'

export type PrInboxEmptyKind = 'credentialPending' | 'credentialBusy' | 'noPullRequests'

export const PR_INBOX_BUSY_FOLLOW_UP = `Follow the request in ${BACKGROUND_TASK_COPY.heading}.`

export const PR_INBOX_EMPTY_STATES: Record<PrInboxEmptyKind, { icon: IconName; line: string; detail: string; dataUi: string }> = {
  credentialPending: {
    icon: 'key',
    line: CREDENTIAL_STORE_COPY.unavailable,
    detail: `${CREDENTIAL_STORE_COPY.detail} Follow the request in ${BACKGROUND_TASK_COPY.heading}.`,
    dataUi: 'pr-inbox.approval-pending',
  },
  credentialBusy: {
    icon: 'key',
    line: CREDENTIAL_STORE_COPY.busy,
    detail: 'Pull requests load as soon as the keychain answers.',
    dataUi: 'pr-inbox.keychain-busy',
  },
  noPullRequests: {
    icon: 'pullRequests',
    line: 'No open pull requests in this bucket.',
    detail: 'Pull requests from every connected account appear here.',
    dataUi: 'pr-inbox.empty',
  },
}

export const PR_INBOX_COPY = {
  pageDescription: 'Review local changes and pull requests from connected providers.',
  localScope: 'Local',
  noAccounts: 'Connect a GitHub or GitLab account in Settings → Git host accounts to load provider pull requests.',
  tabs: 'Pull request inbox',
  allBuckets: 'All pull requests',
  draft: 'Draft',
  loading: 'Loading pull requests…',
  syncing: 'Syncing pull requests…',
  refresh: 'Refresh',
  filters: 'Filters',
  clauseFilterChip: (field: string, value: string, negated: boolean) => `${negated ? 'Not ' : ''}${field}: ${value}`,
  draftsExcludedFilterChip: 'Drafts excluded',
  unsupportedFilterChip: 'Other filter conditions',
  removeFilter: (label: string) => `Remove ${label} filter`,
  hiddenByFilter: (count: number) => `${count} hidden by filter`,
  empty: PR_INBOX_EMPTY_STATES.noPullRequests.line,
  emptyDetail: PR_INBOX_EMPTY_STATES.noPullRequests.detail,
  unavailable: 'Pull requests are unavailable for this bucket.',
  unavailableDetail: 'Refresh to try loading pull requests again.',
  truncated: 'Only the most recent pull requests are shown. Narrow the filter to see others.',
  reconnect: 'Reconnect this account in Settings → Git host accounts to include its pull requests.',
  neverSynced: 'This account has not synced yet. Refresh to load its pull requests.',
  teamCurrent: (teams: number) => `Team membership is current (${pluralize(teams, 'team')}).`,
  teamRefreshed: (teams: number) => `Team membership refreshed (${pluralize(teams, 'team')}).`,
  teamRefreshFailed: 'Team membership could not be refreshed. Team-routed review requests may be missing.',
  teamUnavailable: 'Team membership is unavailable. Team-routed review requests may be missing.',
  failed: (reason: string) => `Some pull requests could not be refreshed: ${reason}.`,
  accountTruncated: 'An account returned more pull requests than one sync covers.',
  unknownAuthor: 'Unknown author',
  ciStatus: (status: string) => `CI: ${status}`,
  changeSize: (additions: number, deletions: number) => `+${additions} −${deletions}`,
  fileCount: (count: number) => `${pluralize(count, 'file')} changed`,
  changeSizeTooLarge: 'Change size unavailable: too large to calculate',
  includeDrafts: 'Include drafts',
  applyFilter: 'Apply filter',
  clearFilter: 'Clear filter',
  savedFilters: 'Saved filters',
  noSavedFilter: 'Unsaved filter',
  filterName: 'Filter name',
  saveFilter: 'Save filter',
  saveFilterAsView: 'Save as saved view',
  deleteFilter: 'Delete saved filter',
  saveFilterFailed: 'Could not save this pull request filter.',
  deleteFilterFailed: 'Could not delete this pull request filter.',
  lastUsedFilterFailed: 'This filter will not be restored next time.',
  rejectedFilters: (count: number) => `${count} saved filter(s) could not be loaded.`,
  unsupportedFilter: 'This filter uses conditions this view cannot edit; it is applied as saved.',
  invalidPayload: 'The pull request inbox returned malformed data.',
  operationFailed: 'Pull request inbox operation failed.',
  eventsUnavailable: 'Live pull request updates are unavailable; refreshing on a timer instead.',
  pollFailed: 'Automatic pull request refresh failed; retrying later.',
  syncFailed: (reason: string) => `Pull request refresh failed: ${reason}`,
} as const
