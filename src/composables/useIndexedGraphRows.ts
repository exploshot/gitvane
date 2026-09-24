import { countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import type { CommitGraphRow } from '@/composables/useCommitGraphLayout'
import type { IndexedRowMapping } from '@/composables/useIndexedRowMapping'
import { INDEX_COPY } from '@/constants/indexedHistory'
import type { CommitNode, GraphLayoutRow } from '@/types/generated/bindings'

export function indexedGraphRows(
  entries: ReadonlyArray<readonly [number, CommitNode]>,
  mapping: IndexedRowMapping,
  layoutByIndex: ReadonlyMap<number, GraphLayoutRow>,
): CommitGraphRow[] {
  const indices = new Map(entries.map(([index, node]) => [node.sha, mapping.toDisplayRow(index)]))
  const position = (sha: string): number => {
    const index = indices.get(sha)
    if (index === undefined) throw new RangeError(INDEX_COPY.invalidPosition)
    return index
  }
  const commits = entries.map(([index, node]) => {
    const row = layoutByIndex.get(index)
    if (row === undefined || row.sha !== node.sha) throw new RangeError(INDEX_COPY.invalidPosition)
    return { ...row, row: position(row.sha), edges: row.edges.filter(edge => indices.has(edge.parentSha))
      .map(edge => ({ ...edge, parentRow: position(edge.parentSha) })) }
  })
  const worktreeLaneStart = countCommitGraphLanes(commits)
  const commitsBySha = new Map(commits.map(row => [row.sha, row]))
  const worktreeRows = mapping.groups.flatMap((group, groupIndex) => group.worktrees.map((tree, offset) => {
    const head = commitsBySha.get(tree.headOid)
    return { sha: `worktree:${tree.path}`, row: mapping.worktreeRow(groupIndex, offset),
      lane: worktreeLaneStart + offset, worktree: true,
      edges: head === undefined ? [] : [{ parentSha: head.sha, parentLane: head.lane, parentRow: head.row }] }
  }))
  return [...worktreeRows, ...commits]
}
