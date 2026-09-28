export const INDEX_SELECTED_CACHE_LIMIT = 16
export const INDEX_STATUS_RETRIES = 3
export const INDEX_RETRY_MULTIPLIER = 2
export const WIP_POSITION_CONCURRENCY = 2
export const INDEX_OVERSCAN_ROWS = 8
export const INDEX_PARTIAL_VIEWPORT_ROWS = 2
export const INDEX_VISIBLE_ROW_PADDING = INDEX_OVERSCAN_ROWS * 2 + INDEX_PARTIAL_VIEWPORT_ROWS
export const INDEX_COPY = {
  commitNotInIndex: 'The selected commit is not reachable in the current history filter.',
  invalidPosition: 'Invalid indexed commit position',
  invalidRange: 'Invalid indexed history range',
  rangeUnavailable: 'History range unavailable',
  invalidStatus: 'Invalid history index status',
  indexUnavailable: 'History index unavailable',
  historyLoadFailed: 'Couldn’t load commit history. Try loading it again.',
  indexed: 'unique commits indexed',
  indexing: 'Indexing…',
  indexingDetail: 'Counts commits across the current history’s branches and tags, counting each commit once. You can keep browsing.',
  retry: 'Retry',
  history: 'Indexed commit history',
  loadingCommit: 'Loading commit',
  loadedSearch: 'Search covers loaded commits',
  loadingStatus: 'Loading working tree status…',
} as const
