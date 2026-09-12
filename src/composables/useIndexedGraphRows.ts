import { computeCommitGraphLayout, countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import type { CommitGraphRow } from '@/composables/useCommitGraphLayout'
import type { IndexedRowMapping } from '@/composables/useIndexedRowMapping'
import { INDEX_COPY } from '@/constants/indexedHistory'
import type { CommitNode } from '@/types/generated/bindings'

export function indexedGraphRows(
  entries: ReadonlyArray<readonly [number, CommitNode]>,
  mapping: IndexedRowMapping,
  pinnedSha: string | null,
): CommitGraphRow[] {
  const indices = new Map(entries.map(([index, node]) => [node.sha, mapping.toDisplayRow(index)]))
  const position = (sha: string): number => {
    const index = indices.get(sha)
    if (index === undefined) throw new RangeError(INDEX_COPY.invalidPosition)
    return index
  }
  const layout = computeCommitGraphLayout(entries.map(([, node]) => node), pinnedSha)
  const commits = layout.map(row => ({ ...row, row: position(row.sha), lane: row.lane,
    edges: row.edges.map(edge => ({ ...edge, parentRow: position(edge.parentSha), parentLane: edge.parentLane })) }))
  const worktreeLaneStart = countCommitGraphLanes(commits)
  const commitsBySha = new Map(commits.map(row => [row.sha, row]))
  // Groups never overlap in row-space, so the per-group offset is reused
  // across disjoint groups instead of allocating a lane per worktree.
  const worktreeRows = mapping.groups.flatMap((group, groupIndex) => group.worktrees.map((tree, offset) => {
    const head = commitsBySha.get(tree.headOid)
    return { sha: `worktree:${tree.path}`, row: mapping.worktreeRow(groupIndex, offset),
      lane: worktreeLaneStart + offset, worktree: true,
      edges: head === undefined ? [] : [{ parentSha: head.sha, parentLane: head.lane, parentRow: head.row }] }
  }))
  return [...worktreeRows, ...commits]
}
