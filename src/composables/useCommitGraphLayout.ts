import type { GraphLayoutEdge, GraphLayoutRow } from '@/types/generated/bindings'

export type CommitGraphEdge = GraphLayoutEdge
export type CommitGraphRow = GraphLayoutRow & { worktree?: boolean }

export function countCommitGraphLanes(rows: readonly CommitGraphRow[]): number {
  return rows.reduce((max, row) => row.edges.reduce((edgeMax, edge) => Math.max(edgeMax, edge.parentLane + 1), Math.max(max, row.lane + 1)), 0)
}
