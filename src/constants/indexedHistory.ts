export const INDEX_SELECTED_CACHE_LIMIT = 16
export const INDEX_STATUS_RETRIES = 3
export const INDEX_RETRY_MULTIPLIER = 2
export const INDEX_COPY = {
  invalidRange: 'Invalid indexed history range',
  rangeUnavailable: 'History range unavailable',
  invalidStatus: 'Invalid history index status',
  indexUnavailable: 'History index unavailable',
  indexed: 'commits indexed',
  indexing: 'Indexing…',
  indexingDetail: 'Preparing the full history for scrolling. You can keep browsing.',
  retry: 'Retry',
  history: 'Indexed commit history',
  loadingCommit: 'Loading commit',
  loadedSearch: 'Search covers loaded commits',
  loadingStatus: 'Loading working tree status…',
} as const
