import { describe, expect, it } from 'vitest'

import { COMMIT_GRAPH_LANE_COLORS, COMMIT_GRAPH_VISIBLE_LANE_LIMIT, projectedGraphLane } from '@/constants/graph'
import { graphEdgeIndex } from '@/composables/graphEdgeIndex'
import type { CommitGraphRow } from '@/composables/useCommitGraphLayout'

function row(index: number, parents: number[]): CommitGraphRow {
  return { row: index, sha: String(index), lane: 0,
    edges: parents.map(parent => ({ parentRow: parent, parentLane: 1, parentSha: String(parent) })) }
}

function geometry(rows: CommitGraphRow[], first: number, last: number): string[] {
  const clipped = (value: number) => Math.max(-1, Math.min(last - first + 1, value - first + .5))
  return [...new Set(rows.flatMap(item => item.edges.filter(edge =>
    Math.min(item.row, edge.parentRow) < last && Math.max(item.row, edge.parentRow) >= first,
  ).map(edge => `${projectedGraphLane(item.lane)}:${clipped(item.row)}:${projectedGraphLane(edge.parentLane)}:${clipped(edge.parentRow)}:${item.lane % COMMIT_GRAPH_LANE_COLORS.length}`)))].sort()
}

describe('graphEdgeIndex', () => {
  it('matches a reference scan for forward, backward, spanning and disconnected edges', () => {
    const rows = [row(0, [100]), row(1, [2, 10]), row(5, [0, 9]), row(7, []), row(30, [40]), row(90, [95])]
    const query = graphEdgeIndex(rows)
    let windows = 0
    for (let first = 0; first < 110; first++) {
      windows++
      const last = first + 3
      const expected = geometry(rows, first, last)
      expect(geometry(query(first, last), first, last)).toEqual(expected)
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
  it('admits only distinct drawable geometry from 100k spanning overflow edges', () => {
    let sourceReads = 0
    const rows = Array.from({ length: 100_000 }, (_, index) => ({
      ...row(index, [200_000 + index]), lane: COMMIT_GRAPH_VISIBLE_LANE_LIMIT + index,
      get row() { sourceReads++; return index },
      edges: [{ parentRow: 200_000 + index, parentLane: COMMIT_GRAPH_VISIBLE_LANE_LIMIT + index, parentSha: `parent-${index}` }],
    }))
    expect(rows.length).toBe(100_000)
    const query = graphEdgeIndex(rows)
    sourceReads = 0
    const visible = query(150_000, 150_030)
    expect(sourceReads).toBeGreaterThan(0)
    expect(sourceReads).toBeLessThan(2_000)
    expect(visible.flatMap(item => item.edges)).toHaveLength(COMMIT_GRAPH_LANE_COLORS.length)
    expect(geometry(visible, 150_000, 150_030)).toEqual(geometry(rows, 150_000, 150_030))
  })

  it('preserves every visible endpoint and clipped direction in a dense projected graph', () => {
    const rows = Array.from({ length: 180 }, (_, index) => ({
      ...row(index, Array.from({ length: 30 }, (_, parent) => parent * 7)), lane: index % 20,
    }))
    expect(rows.flatMap(item => item.edges)).toHaveLength(5_400)
    const query = graphEdgeIndex(rows)
    for (const first of [0, 1, 20, 70, 150, 200]) {
      const actual = query(first, first + 10)
      const expected = geometry(rows, first, first + 10)
      expect(expected.length).toBeGreaterThan(0)
      expect(geometry(actual, first, first + 10)).toEqual(expected)
    }
  })

})
