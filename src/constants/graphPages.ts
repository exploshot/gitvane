export const GRAPH_PAGES = {
  tokenLimit: 128,
  maxRefs: 10_000,
  yieldDelayMs: 0,
  errorSource: 'History',
  retry: 'Retry history page',
  cancelFailed: 'Could not cancel the history request.',
  loading: 'Loading history snapshot…',
  complete: 'All commits in this snapshot loaded',
  limited: 'Snapshot limit reached; some history is not included',
  invalid: 'The history page did not match its snapshot.',
  missing: 'Commit not found in the captured history.',
  unavailable: 'Commit may be outside the snapshot limit.',
} as const
