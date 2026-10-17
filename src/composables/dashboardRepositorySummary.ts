import { belongsToGroup, isStatusEntry } from '@/composables/useRepositoryStatusGroups'
import { isRecord } from '@/composables/validation'
import { REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import type { BranchRef, RepositoryStatus } from '@/types/generated/bindings'

export type DashboardSummaryPhase = 'loading' | 'ready' | 'stale' | 'unavailable' | 'remoteClosed'

export interface DashboardRepositorySnapshot {
  phase: DashboardSummaryPhase
  status: RepositoryStatus | null
  branches: BranchRef[] | null
  checkedAt: number | null
  message: string | null
  detail: string | null
}

export interface DashboardRepositorySummary {
  head: string | null
  detached: boolean
  changed: number
  conflicts: number
  dirty: number
  ahead: number | null
  behind: number | null
  tracking: 'upstream' | 'none' | 'unknown' | 'detached'
}

export function isDashboardRepositoryStatus(value: unknown): value is RepositoryStatus {
  return isRecord(value)
    && (typeof value.head === 'string' || value.head === null)
    && (typeof value.headSha === 'string' || value.headSha === null)
    && typeof value.detached === 'boolean'
    && Array.isArray(value.entries) && value.entries.every(isStatusEntry)
}

export function isDashboardBranches(value: unknown): value is BranchRef[] {
  return Array.isArray(value) && value.every((branch: unknown) => isRecord(branch)
    && typeof branch.name === 'string' && typeof branch.fullName === 'string'
    && typeof branch.targetSha === 'string' && typeof branch.isHead === 'boolean'
    && (branch.kind === 'localBranch' || branch.kind === 'remoteBranch' || branch.kind === 'tag')
    && (branch.upstream === null || typeof branch.upstream === 'string')
    && typeof branch.ahead === 'number' && Number.isSafeInteger(branch.ahead) && branch.ahead >= 0
    && typeof branch.behind === 'number' && Number.isSafeInteger(branch.behind) && branch.behind >= 0)
}

export function dashboardRepositorySummary(snapshot: DashboardRepositorySnapshot): DashboardRepositorySummary | null {
  const status = snapshot.status
  if (status === null || !isDashboardRepositoryStatus(status)) return null
  const conflicts = new Set(status.entries.filter((entry) =>
    entry.indexStatus === 'conflicted' || entry.worktreeStatus === 'conflicted').map((entry) => entry.path))
  const changed = new Set(status.entries.filter((entry) => !conflicts.has(entry.path)
    && REPOSITORY_STATUS_GROUPS.some((group) => belongsToGroup(entry, group))).map((entry) => entry.path))
  const head = snapshot.branches?.find((branch) => branch.isHead && branch.kind === 'localBranch' && branch.name === status.head)
  const upstream = !status.detached && head !== undefined && head.upstream !== null && head.upstream.length > 0
  return {
    head: status.head,
    detached: status.detached,
    changed: changed.size,
    conflicts: conflicts.size,
    dirty: changed.size + conflicts.size,
    ahead: upstream ? head.ahead : null,
    behind: upstream ? head.behind : null,
    tracking: status.detached ? 'detached' : head === undefined ? 'unknown' : upstream ? 'upstream' : 'none',
  }
}
