export const DIFF_FILE_STATS = {
  batchSize: 32,
  workers: 2,
  unknown: '…',
  updating: 'Updating changed line counts',
  pending: 'Counting changed lines in the background',
  unavailable: '—',
  binary: 'Binary',
  invalid: 'The diff count response was invalid.',
  failed: 'Unable to count changed lines.',
} as const
