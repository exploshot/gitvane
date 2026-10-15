export const INDEX_SELECTED_CACHE_LIMIT = 16
export const INDEX_STATUS_RETRIES = 3
export const INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS = 8
export const INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS = 8
export const INDEX_FAILURE_MAX_ATTEMPTS = 8
export const INDEX_BUSY_ERROR_CODE = 'busy'
export const INDEX_RETRY_MULTIPLIER = 2
export const WIP_POSITION_CONCURRENCY = 2
export const WIP_POSITION_MAX_ATTEMPTS = 3
export const INDEX_OVERSCAN_ROWS = 8
export const INDEX_PARTIAL_VIEWPORT_ROWS = 2
export const INDEX_VISIBLE_ROW_PADDING = INDEX_OVERSCAN_ROWS * 2 + INDEX_PARTIAL_VIEWPORT_ROWS
export const INDEX_COPY = {
  commitNotInIndex: 'The selected commit is not reachable in the current history filter.',
  invalidPosition: 'Invalid indexed commit position',
  invalidRange: 'Invalid indexed history range',
  rangeUnavailable: 'History range unavailable',
  rangeRetryExhausted: 'History rows did not become available. Retry to try again.',
  invalidStatus: 'Invalid history index status',
  indexUnavailable: 'History index unavailable',
  indexRetryExhausted: 'History indexing did not become available. Retry to try again.',
  positionLookupFailed: 'Couldn’t locate the working tree position after repeated attempts. Refresh history to try again.',
  historyLoadFailed: 'Couldn’t load commit history. Try loading it again.',
  retry: 'Retry',
  history: 'Indexed commit history',
  loadedSearch: 'Search covers loaded commits',
  loadingStatus: 'Loading working tree status…',
} as const
export const INDEX_BACKGROUND_MIN_NEW_COMMITS = 200
