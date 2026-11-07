import type { IpcError, IpcRefusal } from '@/types/generated/bindings'

type IpcBusyRefusal = Extract<IpcRefusal, { kind: 'busy' }>['reason']

export const DEFAULT_STALE_AFTER_DAYS = 30
export const MIN_STALE_AFTER_DAYS = 1
export const MAX_STALE_AFTER_DAYS = 3650
export const BRANCH_HEALTH_LEASE_REFUSAL_REASON = 'repositoryLease' satisfies IpcBusyRefusal
export const BRANCH_HEALTH_OCCUPIED_CODE = 'worktree_occupied_by_agent' satisfies IpcError['code']
export const BRANCH_HEALTH_BUSY_BLOCKERS: ReadonlyMap<IpcError['code'], string> = new Map<IpcError['code'], string>([
  ['busy', 'repository mutation lease held by another operation'],
  ['worktree_locked_by_agent', 'worktree locked by an agent'],
])
export const BRANCH_HEALTH_LEASE_GATED_CODES: ReadonlySet<IpcError['code']> = new Set<IpcError['code']>(['busy'])
export function branchHealthBlocker(error: IpcError): string | undefined {
  if (error.code === BRANCH_HEALTH_OCCUPIED_CODE) return error.message
  const leaseBusy = error.refusal?.kind === 'busy' && error.refusal.reason === BRANCH_HEALTH_LEASE_REFUSAL_REASON
  if (BRANCH_HEALTH_LEASE_GATED_CODES.has(error.code) && !leaseBusy) return undefined
  return BRANCH_HEALTH_BUSY_BLOCKERS.get(error.code)
}
export const BRANCH_HEALTH_COPY = {
  heading: 'Branch health',
  hint: 'Find branches that are safe to remove and keep active work in view.',
  base: 'Compare against',
  staleAfter: 'Stale after',
  daysUnit: 'days',
  refresh: 'Refresh branch health',
  age: 'Age',
  ahead: 'Ahead',
  behind: 'Behind',
  status: 'Status',
  branch: 'Branch',
  selection: 'Select',
  debt: 'Debt',
  cleanup: 'Cleanup queue',
  eligibleCount: (count: number) => `${count} eligible`,
  nothingToClean: 'Nothing to clean up',
  nothingToCleanHint: 'Protected and checked out branches remain visible below.',
  notEligible: 'This branch is not eligible for cleanup',
  merged: 'Merged, still present',
  stale: 'Stale',
  protected: 'Protected from cleanup',
  worktreeProtected: 'Checked out in a worktree',
  unavailable: 'Branch health is unavailable for this repository.',
  openGraph: (name: string) => `Open ${name} in graph`,
  select: (name: string) => `Select ${name} for deletion`,
  deleteSelected: (count: number) => `Delete ${count} ${count === 1 ? 'branch' : 'branches'}`,
  confirm: (count: number) => `Delete ${count} selected branches?`,
  confirmDelete: 'Delete branches',
  cancel: 'Cancel',
  invalidDays: 'Enter a whole number within the allowed range.',
  unknown: 'Unavailable',
  days: (days: number) => `${days} d`,
  mutationFailed: 'Branch cleanup could not finish.',
  skippedBusy: (name: string, blocker: string) => `Skipped ${name}: ${blocker}`,
  reason: {
    unknown: 'Tip or activity unavailable',
    merged: 'Merged into base; branch remains',
    stale: 'No recent activity',
    diverged: 'Diverged from base',
    current: 'Active branch',
  },
} as const
