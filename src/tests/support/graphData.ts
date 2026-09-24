import type { CommitGraph, CommitNode } from '@/types/generated/bindings'

export function graphData(nodes: CommitNode[]): CommitGraph {
  const positions = new Map(nodes.map((node, row) => [node.sha, row]))
  return { nodes, layout: nodes.map((node, row) => ({ sha: node.sha, row, lane: 0,
    edges: node.parents.flatMap(parentSha => {
      const parentRow = positions.get(parentSha)
      return parentRow === undefined ? [] : [{ parentSha, parentRow, parentLane: 0 }]
    }) })) }
}
