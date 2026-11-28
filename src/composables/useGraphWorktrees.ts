import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { isWorktreeState } from '@/composables/useWorktrees'
import type { WorktreeRow } from '@/composables/useWorktrees'
import { REPOSITORY_STATUS_COPY, isConflictedEntry } from '@/constants/repositoryStatus'
import type { RepositoryStatus } from '@/types/generated/bindings'

export interface GraphWorktree {
  path: string
  headOid: string
  branchName: string | null
  changeCount: number
  isCurrent: boolean
  counts?: GraphChangeCounts
}

export interface GraphChangeCounts { modified: number; added: number; deleted: number; conflicted: number }

function changeCounts(status: RepositoryStatus): GraphChangeCounts | null {
  if (!Array.isArray(status.entries)) return null
  const paths = new Map<string, keyof GraphChangeCounts>()
  for (const entry of status.entries) {
    if (typeof entry !== 'object' || entry === null || typeof entry.path !== 'string'
      || !Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.indexStatus)
      || !Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.worktreeStatus)) return null
    const states = [entry.indexStatus, entry.worktreeStatus]
    if (states.every(state => state === 'unmodified' || state === 'ignored')) continue
    const kind = isConflictedEntry(entry) ? 'conflicted' : states.includes('deleted') ? 'deleted'
      : states.some(state => state === 'added' || state === 'untracked' || state === 'copied') ? 'added' : 'modified'
    paths.set(entry.path, kind)
  }
  const counts: GraphChangeCounts = { modified: 0, added: 0, deleted: 0, conflicted: 0 }
  for (const kind of paths.values()) counts[kind] += 1
  return counts
}

export function collectGraphWorktrees(
  rows: readonly WorktreeRow[],
  currentPath: string | null,
  currentStatus: RepositoryStatus | null,
  currentRemoteWorktreePath?: string | null,
): GraphWorktree[] {
  const isRemote = isRemoteRepository(currentPath)
  const remotePathToExclude = isRemote && typeof currentRemoteWorktreePath === 'string'
    ? currentRemoteWorktreePath
    : null
  const worktrees = new Map<string, GraphWorktree>()
  for (const row of rows) {
    if (row.error !== null || !isWorktreeState(row.state) || row.worktree.path === currentPath
      || (remotePathToExclude !== null && row.worktree.path === remotePathToExclude)
      || row.worktree.path !== row.state.worktree.path) continue
    const status = row.state.status
    const counts = changeCounts(status)
    if (counts === null || status.headSha === null) continue
    worktrees.set(row.worktree.path, {
      path: row.worktree.path, headOid: status.headSha, branchName: status.head,
      counts, changeCount: counts.modified + counts.added + counts.deleted + counts.conflicted, isCurrent: false,
    })
  }
  if (currentPath !== null && currentStatus !== null && typeof currentStatus.headSha === 'string') {
    const counts = changeCounts(currentStatus)
    if (counts !== null) {
      worktrees.set(currentPath, {
        path: currentPath, headOid: currentStatus.headSha, branchName: currentStatus.head,
        counts, changeCount: counts.modified + counts.added + counts.deleted + counts.conflicted, isCurrent: true,
      })
    }
  }
  return [...worktrees.values()]
}
