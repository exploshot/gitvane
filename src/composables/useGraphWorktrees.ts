import { isWorktreeState } from '@/composables/useWorktrees'
import type { WorktreeRow } from '@/composables/useWorktrees'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import type { RepositoryStatus } from '@/types/generated/bindings'

export interface GraphWorktree {
  path: string
  headOid: string
  branchName: string | null
  changeCount: number
  isCurrent: boolean
}

function changeCount(status: RepositoryStatus): number | null {
  if (!Array.isArray(status.entries)) return null
  const paths = new Set<string>()
  for (const entry of status.entries) {
    if (typeof entry !== 'object' || entry === null || typeof entry.path !== 'string'
      || !Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.indexStatus)
      || !Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.worktreeStatus)) return null
    if (![entry.indexStatus, entry.worktreeStatus].every((state) => state === 'unmodified' || state === 'ignored')) paths.add(entry.path)
  }
  return paths.size
}

export function collectGraphWorktrees(
  rows: readonly WorktreeRow[],
  currentPath: string | null,
  currentStatus: RepositoryStatus | null,
): GraphWorktree[] {
  const worktrees = new Map<string, GraphWorktree>()
  for (const row of rows) {
    if (row.error !== null || !isWorktreeState(row.state) || row.worktree.path === currentPath
      || row.worktree.path !== row.state.worktree.path) continue
    const status = row.state.status
    const count = changeCount(status)
    if (count === null || status.headSha === null) continue
    worktrees.set(row.worktree.path, {
      path: row.worktree.path, headOid: status.headSha, branchName: status.head,
      changeCount: count, isCurrent: false,
    })
  }
  if (currentPath !== null && currentStatus !== null && typeof currentStatus.headSha === 'string') {
    const count = changeCount(currentStatus)
    if (count !== null) {
      worktrees.set(currentPath, {
        path: currentPath, headOid: currentStatus.headSha, branchName: currentStatus.head,
        changeCount: count, isCurrent: true,
      })
    }
  }
  return [...worktrees.values()]
}
