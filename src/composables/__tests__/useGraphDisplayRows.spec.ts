import { describe, expect, it } from 'vitest'

import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { graphDisplayRows, graphFilterDisplayRows } from '@/composables/useGraphDisplayRows'
import type { GraphWorktree } from '@/composables/useGraphWorktrees'

const worktree: GraphWorktree = { path: '/work/feature', headOid: childCommit.sha, branchName: 'feature', changeCount: 2, isCurrent: false }
const backendLayout = [
  { sha: childCommit.sha, row: 0, lane: 0, edges: [{ parentSha: rootCommit.sha, parentLane: 0, parentRow: 1 }] },
  { sha: rootCommit.sha, row: 1, lane: 0, edges: [] },
]

describe('graphDisplayRows', () => {
  it('uses backend lane identities and rejects a mismatched graph response', () => {
    const layout = backendLayout.map((row, index) => ({ ...row, lane: index + 3,
      edges: row.edges.map(edge => ({ ...edge, parentLane: 4 })) }))
    const rows = graphDisplayRows([childCommit, rootCommit], new Map(), [], layout)
    expect(layout.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(layout.length)
    expect(rows.map(row => row.graph.lane)).toEqual([3, 4])
    expect(rows[0]?.graph.edges[0]?.parentLane).toBe(4)
    expect(() => graphDisplayRows([childCommit, rootCommit], new Map(), [], layout.slice(1))).toThrow(RangeError)
  })
  it('inserts real WIP rows before their matching head and remaps commit edges', () => {
    const rows = graphDisplayRows([childCommit, rootCommit], new Map(), [worktree], backendLayout)
    expect(rows).toHaveLength(3)
    expect(rows.map((row) => row.kind)).toEqual(['worktree', 'commit', 'commit'])
    expect(rows.map((row) => row.graph.row)).toEqual([0, 1, 2])
    expect(rows[0]!.graph.edges).toEqual([{ parentSha: childCommit.sha, parentRow: 1, parentLane: rows[1]!.graph.lane }])
    expect(rows[1]!.graph.edges).toEqual([{ parentSha: rootCommit.sha, parentRow: 2, parentLane: rows[2]!.graph.lane }])
  })

  it('keeps two worktrees on the same head distinct and connected to that head', () => {
    const rows = graphDisplayRows([childCommit, rootCommit], new Map(), [worktree, { ...worktree, path: '/work/review' }], backendLayout)
    expect(rows).toHaveLength(4)
    const worktreeRows = rows.filter((row) => row.kind === 'worktree')
    expect(worktreeRows).toHaveLength(2)
    expect(new Set(worktreeRows.map((row) => row.key)).size).toBe(2)
    for (const row of worktreeRows) expect(row.graph.edges[0]!.parentRow).toBe(2)
  })

  it('includes the head as context for worktree search without inventing filtered ancestry', () => {
    const rows = graphDisplayRows([childCommit, rootCommit], new Map(), [worktree], backendLayout, '/work/FEATURE')
    expect(rows).toHaveLength(2)
    expect(rows.map((row) => row.kind)).toEqual(['worktree', 'commit'])
    expect(rows[1]!.graph.sha).toBe(childCommit.sha)
    expect(rows[1]!.graph.edges).toEqual([])
  })

  it('searches commit subjects and drops worktrees whose heads are outside the loaded graph', () => {
    const rows = graphDisplayRows([childCommit, rootCommit], new Map(), [{ ...worktree, headOid: 'not-loaded' }], backendLayout, 'Initial commit')
    expect(rows).toHaveLength(1)
    expect(rows[0]!.kind).toBe('commit')
    expect(rows[0]!.graph.sha).toBe(rootCommit.sha)
  })

  it('does not alter the supplied commit objects or their parent relationships', () => {
    const commits = [childCommit, rootCommit]
    const before = structuredClone(commits)
    expect(graphDisplayRows(commits, new Map(), [worktree], backendLayout)).toHaveLength(3)
    expect(commits).toEqual(before)
  })

  it('projects filtered rows from reusable geometry with the same WIP and ancestry coordinates', () => {
    const commits = [childCommit, rootCommit]
    const worktrees = [worktree, { ...worktree, path: '/work/review' }]
    const base = graphDisplayRows(commits, new Map(), worktrees, backendLayout)
    const queries = ['/work/feature', 'Initial commit', 'missing']
    expect(base.length).toBeGreaterThan(0)
    for (const query of queries) {
      const filtered = graphFilterDisplayRows(base, new Map(), query)
      expect(filtered).toEqual(graphDisplayRows(commits, new Map(), worktrees, backendLayout, query))
    }
    expect(base[0]!.graph.edges[0]!.parentRow).toBe(2)
  })
})
