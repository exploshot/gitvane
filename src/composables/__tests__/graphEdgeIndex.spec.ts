import { describe, expect, it } from 'vitest'

import { graphEdgeIndex } from '@/composables/graphEdgeIndex'
import type { CommitGraphRow } from '@/composables/useCommitGraphLayout'

function row(index: number, parents: number[]): CommitGraphRow {
  return { row: index, sha: String(index), lane: 0,
    edges: parents.map(parent => ({ parentRow: parent, parentLane: 1, parentSha: String(parent) })) }
}

describe('graphEdgeIndex', () => {
  it('matches a reference scan for forward, backward, spanning and disconnected edges', () => {
    const rows = [row(0, [100]), row(1, [2, 10]), row(5, [0, 9]), row(7, []), row(30, [40]), row(90, [95])]
    const query = graphEdgeIndex(rows)
    let windows = 0
    for (let first = 0; first < 110; first++) {
      windows++
      const last = first + 3
      const expected = rows.filter(item => item.edges.some(edge => Math.min(item.row, edge.parentRow) < last && Math.max(item.row, edge.parentRow) >= first))
      expect(query(first, last)).toEqual(expected)
    }
    expect(windows).toBe(110)
    expect(query(50, 53).map(item => item.sha)).toEqual(['0'])
    expect(query(1, 1)).toEqual([])
    expect(graphEdgeIndex([])(0, 1)).toEqual([])
  })

  it('queries a 100k viewport without rereading the original edge arrays', () => {
    let reads = 0
    const rows = Array.from({ length: 100_000 }, (_, index) => {
      const entry = row(index, [index + 1])
      return { ...entry, get edges() { reads++; return entry.edges } }
    })
    expect(rows.length).toBe(100_000)
    const query = graphEdgeIndex(rows)
    reads = 0
    const visible = query(50_000, 50_030)
    expect(visible.map(item => item.sha)).toEqual(Array.from({ length: 31 }, (_, index) => String(49_999 + index)))
    expect(reads).toBe(0)
  })
})
