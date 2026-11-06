import type { PrQueryState, PrReviewDecision, PrStaleReason, PrSyncStatus, PullRequestDisplay, SurfaceDensity } from '@/types/generated/bindings'
import type { StatusTone } from '@/constants/shell'

// see NGG-228
export const PR_ROW_HEIGHT_PX = 40
export const PR_DASHBOARD_ROW_HEIGHT_PX = { comfortable: 112, compact: 88, spacious: 136 } as const satisfies Record<SurfaceDensity, number>
export const PR_LIST_OVERSCAN_ROWS = 6
export const PR_PAGE_SIZE = 50
export const PR_LIST_WINDOW_LIMIT = 2000 // see NGG-227
export const PR_SEARCH_DEBOUNCE_MS = 200
export const PR_SEARCH_MAX_PAGES = 8
export const PR_UNKNOWN_AUTHOR_INITIALS = '?'
export const PR_UNKNOWN_AUTHOR_LABEL = 'Unknown author'
export const PR_CHECK_SUCCESS_STATES = new Set(['success', 'successful'])
export const PR_CHECK_FAILURE_STATES = new Set(['failure', 'failed', 'error', 'cancelled', 'timed_out', 'action_required', 'timedout', 'actionrequired', 'stale'])
export const PR_CHECK_NEUTRAL_STATES = new Set(['neutral', 'skipped'])

export type PrFilterPillId = 'open' | 'closed' | 'merged' | 'all'

export const PR_FILTER_LABEL: Record<PrFilterPillId, string> = {
  open: 'Open', closed: 'Closed', merged: 'Merged', all: 'All states',
}

// see NGG-228: unavailable provider facts remain explicit.
export const PR_DISPLAY_UNAVAILABLE: PullRequestDisplay = {
  draft: null, headBranch: null, baseBranch: null, ciRollup: null,
  ciSuccessCount: null, ciFailureCount: null, ciPendingCount: null,
  reviewers: null, commentCount: null, additions: null, deletions: null,
  changedFileCount: null, labels: null, description: null, stackPosition: null,
}
export const PR_FILTER_PILLS: readonly { id: PrFilterPillId; label: string }[] = [
  { id: 'open', label: PR_FILTER_LABEL.open },
  { id: 'closed', label: PR_FILTER_LABEL.closed },
  { id: 'merged', label: PR_FILTER_LABEL.merged },
  { id: 'all', label: PR_FILTER_LABEL.all },
] as const

export const DEFAULT_PR_FILTER: PrFilterPillId = 'open'

export type PrSortOptionId = 'numberDesc' | 'numberAsc' | 'titleAsc'

export const PR_SORT_OPTIONS: readonly { id: PrSortOptionId; label: string }[] = [
  { id: 'numberDesc', label: 'Newest number' },
  { id: 'numberAsc', label: 'Oldest number' },
  { id: 'titleAsc', label: 'Title A-Z' },
] as const

export const DEFAULT_PR_SORT: PrSortOptionId = 'numberDesc'

export const PR_REVIEW_DECISION_COPY: Record<PrReviewDecision, string> = {
  approved: 'Approved',
  changesRequested: 'Changes requested',
  reviewRequired: 'Review required',
}
export const PR_REVIEW_DECISION_DEFAULT: PrReviewDecision = 'reviewRequired'

export const PR_REVIEW_DECISION_TONE: Record<PrReviewDecision, StatusTone> = {
  approved: 'success',
  changesRequested: 'danger',
  reviewRequired: 'warning',
}

export const PR_STATE_COPY: Record<PrQueryState, string> = { open: 'Open', merged: 'Merged', closed: 'Closed', locked: 'Locked' }
export const PR_STATE_TONE: Record<PrQueryState, StatusTone> = {
  open: 'success', merged: 'neutral', closed: 'neutral', locked: 'neutral',
}

export const PR_STALE_REASON_COPY: Record<PrStaleReason, string> = {
  refreshInProgress: 'sync in progress',
  refreshStalled: 'sync stalled, retry needed',
  authentication: 'sign in again to refresh',
  rateLimited: 'provider rate limit reached',
  provider: 'provider error',
  invalidPage: 'sync cursor was rejected',
  pageCap: 'sync stopped at the page cap',
}

export const PR_SYNC_STATUS_COPY: Record<PrSyncStatus, string> = {
  partial: 'Some pull requests could not be synced.',
  complete: 'Pull requests are up to date.',
  failed: 'The last pull request sync did not finish.',
}

export type PrEmptyStateKind =
  | 'none'
  | 'loading'
  | 'noOpenPrs'
  | 'filteredOut'
  | 'offline'
  | 'syncError'
  | 'listError'
  | 'syncUnsupported'

export const PR_DASHBOARD_COPY = {
  heading: 'Pull requests',
  searchLabel: 'Search pull requests by title or author',
  searchPlaceholder: 'Search pull requests…',
  sortLabel: 'Sort pull requests',
  filterLabel: 'Filter pull requests by state',
  sync: 'Sync',
  notSynced: 'Not synced yet',
  syncing: 'Syncing pull requests',
  loading: 'Loading pull requests…',
  noOpenPrs: 'No pull requests match this filter.',
  noOpenPrsDetail: (filter: string) => filter === PR_FILTER_LABEL.all
    ? 'No pull requests are cached. Sync this repository to load them.'
    : `No ${filter.toLowerCase()} pull requests are cached. Sync this repository or show all states.`,
  showAllStates: 'Show all states',
  filteredOut: 'No pull requests match your search.',
  filteredOutDetail: 'Clear the search field or choose a different filter.',
  offline: 'Pull request data is offline.',
  offlineDetail: 'This repository has not completed a sync yet. Sync when a connection is available.',
  syncError: 'The last sync failed.',
  syncErrorFor: (repository: string) => `The last sync of ${repository} failed.`,
  retrySync: 'Retry sync',
  syncAuthenticationError: 'Sign in again to sync pull requests.',
  syncValidationError: 'The pull request sync could not be completed.',
  syncErrorDetail: 'Retry the sync or check the connected account.',
  listError: 'Pull requests could not be loaded.',
  listErrorDetail: 'The cached page failed to load. Retry when the connection is available.',
  listAuthenticationError: 'Sign in again to load pull requests.',
  listValidationError: 'This pull request view could not be loaded. Check its conditions.',
  syncUnsupported: 'Pull request sync is not supported for this account.',
  syncUnsupportedDetail: 'The provider cannot sync change requests. Cached pull requests may be stale.',
  operationFailed: 'Pull request operation failed.',
  checksUnavailable: 'Checks unavailable',
  checksSummary: (success: number, failure: number, pending: number) => `${success} passed, ${failure} failed, ${pending} pending`,
  checksSummaryWithNeutral: (success: number, failure: number, neutral: number, pending: number) => `${success} passed, ${failure} failed, ${neutral} neutral or skipped, ${pending} pending`,
  reviewUnavailable: 'Review decision unavailable',
  noReviewDecision: 'No review decision',
  reviewerUnavailable: 'Reviewers unavailable',
  noReviewers: 'No reviewers',
  descriptionUnavailable: 'Description unavailable',
  activityUnavailable: 'Update time unavailable',
  detailsUnavailable: 'Comments, diff statistics, files, and stack position unavailable',
  preview: 'Pull request preview',
  description: 'Description',
  checks: 'Checks',
  reviewers: 'Reviewers',
  openReview: 'Open review',
  closePreview: 'Close preview',
  updated: (time: string) => `Updated ${time}`,
  fresh: (relative: string) => `Synced ${relative}`,
  stale: (relative: string, reason: string) => `Stale since ${relative} (${reason})`,
  staleUnknown: (repository: string, reason: string) => `Stale: ${repository} (${reason})`,
  truncated: 'Only the most recently cached pull requests are shown.',
  loadMore: 'Load more',
  draft: 'Draft',
  comments: (count: number) => count === 1 ? '1 comment' : `${count} comments`,
} as const
