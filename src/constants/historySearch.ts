export const HISTORY_SEARCH_COPY = {
  heading: 'Search code history',
  stringMode: 'String (-S)',
  regexMode: 'Changed lines (-G)',
  pattern: 'String or regex',
  path: 'Repository path (optional)',
  patternPlaceholder: 'Search text',
  pathPlaceholder: 'Path filter',
  search: 'Search',
  open: 'Search code history',
  close: 'Close code history search',
  unavailable: 'Repository history is unavailable.',
  invalid: 'Enter a search pattern.',
  invalidResult: 'History search returned an invalid result.',
  failed: 'History search is unavailable.',
  empty: 'No matching commits.',
  truncated: 'Search stopped at its commit or result bound.',
} as const

export const HISTORY_SEARCH_JOB_KEY = 'history-search'
export const HISTORY_SEARCH_POLL_MS = 250
export const HISTORY_SEARCH_MAX_PATTERN_BYTES = 4096
export const HISTORY_SEARCH_MAX_HITS = 500
export const HISTORY_SEARCH_MAX_EXAMINED = 10_000
export const HISTORY_SEARCH_SHORT_SHA_CHARS = 7
