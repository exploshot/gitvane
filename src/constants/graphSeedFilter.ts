export const GRAPH_SEED_FILTER = {
  maxRefs: 10000,
  maxRefLength: 4096,
  maxFetchAttempts: 3,
  refreshChanged: 'The commit graph kept changing while refreshing. Try again.',
  show: 'Show in graph',
  unsolo: 'Stop showing only this branch',
  clear: 'Show all branches',
  hidden: 'Hidden branches',
  solo: 'Showing only',
  hint: 'Filters which branches seed history. Commits reachable from another visible branch remain visible.',
} as const
