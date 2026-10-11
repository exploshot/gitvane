export const DEFAULT_STALE_AFTER_DAYS = 30
export const MIN_STALE_AFTER_DAYS = 1
export const MAX_STALE_AFTER_DAYS = 3650
export const BRANCH_HEALTH_LOCAL_REF_PREFIX = 'refs/heads/'
export const BRANCH_HEALTH_SKELETON_ROWS = 6

export const BRANCH_HEALTH_COPY = {
  heading: 'Branch health',
  base: 'Compare against',
  staleAfter: 'Stale after days',
  age: 'Age',
  ahead: 'Ahead',
  behind: 'Behind',
  status: 'Status',
  branch: 'Branch',
  selection: 'Select',
  debt: 'Debt',
  cleanup: 'Cleanup queue',
  merged: 'Merged, still present',
  stale: 'Stale',
  protected: 'Protected from cleanup',
  worktreeProtected: 'Checked out in a worktree',
  unavailable: 'Branch health is unavailable for this repository.',
  empty: 'No local branches are available.',
  loading: 'Loading branch health…',
  retry: 'Retry',
  openGraph: (name: string) => `Open ${name} in graph`,
  select: (name: string) => `Select ${name} for deletion`,
  deleteSelected: 'Delete selected branches',
  confirm: (count: number) => `Delete ${count} selected branches?`,
  confirmDelete: 'Delete branches',
  cancel: 'Cancel',
  invalidDays: 'Enter a whole number within the allowed range.',
  unknown: 'Unavailable',
  days: (days: number) => `${days} d`,
  mutationFailed: 'Branch cleanup could not finish.',
  reason: {
    unknown: 'Tip or activity unavailable',
    merged: 'Merged into base; branch remains',
    stale: 'No recent activity',
    diverged: 'Diverged from base',
    current: 'Active branch',
  },
} as const
