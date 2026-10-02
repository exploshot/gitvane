import { describe, expect, it } from 'vitest'
import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { graphDisplayRows } from '@/composables/useGraphDisplayRows'
import { countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import { indexedGraphRows } from '@/composables/useIndexedGraphRows'
import { buildIndexedRowMapping } from '@/composables/useIndexedRowMapping'
import type { WorktreeRowGroup } from '@/composables/useIndexedRowMapping'

const trees = ['/one', '/two'].map(path => ({ path, headOid: childCommit.sha, branchName: 'feature', changeCount: 1, isCurrent: false }))
const backendLayout = [
  { sha: childCommit.sha, row: 0, lane: 0, edges: [{ parentSha: rootCommit.sha, parentLane: 0, parentRow: 1 }] },
  { sha: rootCommit.sha, row: 1, lane: 0, edges: [] },
]
const indexedLayout = new Map(backendLayout.map((row, index) => [index, row]))

describe('WIP lanes in both graph renderers', () => {
  it('places each WIP directly above its HEAD in the same lane', () => {
    const commits = [childCommit, rootCommit]
    const groups: WorktreeRowGroup[] = [{ commitPosition: 0, worktrees: trees }]
    const mapping = buildIndexedRowMapping(groups)
    const variants = [graphDisplayRows(commits, new Map(), trees, backendLayout).map(row => row.graph), indexedGraphRows(commits.map((node, i) => [i, node]), mapping, indexedLayout)]
    let renderedRows = 0
    for (const rows of variants) {
      renderedRows += rows.length
      expect(rows).toHaveLength(commits.length + trees.length)
      const head = rows.find(row => row.sha === childCommit.sha)!
      const wips = rows.filter(row => row.worktree)
      expect(wips).toHaveLength(trees.length)
      expect(wips.every(row => row.lane === head.lane && row.row < head.row)).toBe(true)
      for (const wip of wips) expect(wip.edges).toEqual([{ parentSha: head.sha, parentRow: head.row, parentLane: head.lane }])
    }
    expect(renderedRows).toBeGreaterThan(0)
  })

  it('waits for the HEAD lane before drawing a sparse WIP node', () => {
    const groups: WorktreeRowGroup[] = [{ commitPosition: 50, worktrees: trees }]
    const mapping = buildIndexedRowMapping(groups)
    const rows = indexedGraphRows([[700, rootCommit]], mapping, new Map([[700, backendLayout[1]!]]))
    expect(rows).toHaveLength(1)
    const wips = rows.filter(row => row.worktree)
    expect(wips).toHaveLength(0)
    expect(rows.find(row => row.sha === rootCommit.sha)?.row).toBe(702)
  })

  it('renders no row at all for a worktree whose HEAD has not been resolved', () => {
    const mapping = buildIndexedRowMapping([])
    const rows = indexedGraphRows([[700, rootCommit]], mapping, new Map([[700, backendLayout[1]!]]))
    expect(rows).toHaveLength(1)
    expect(rows.filter(row => row.worktree)).toHaveLength(0)
    expect(rows[0]!.row).toBe(700)
  })
})

it('does not push the primary commit lane into overflow when many worktrees exist', () => {
  const worktrees = Array.from({ length: 20 }, (_, index) => ({ ...trees[0]!, path: `/tree-${index}` }))
  const commits = [childCommit, rootCommit]
  const groups: WorktreeRowGroup[] = [{ commitPosition: 0, worktrees }]
  const mapping = buildIndexedRowMapping(groups)
  const variants = [graphDisplayRows(commits, new Map(), worktrees, backendLayout).map(row => row.graph), indexedGraphRows(commits.map((node, i) => [i, node]), mapping, indexedLayout)]
  let renderedRows = 0
  for (const rows of variants) {
    renderedRows += rows.length
    expect(rows.filter(row => row.worktree)).toHaveLength(worktrees.length)
    expect(rows.find(row => row.sha === childCommit.sha)?.lane).toBe(0)
    expect(rows.find(row => row.sha === rootCommit.sha)?.lane).toBe(0)
  }
  expect(renderedRows).toBeGreaterThan(0)
})

it('keeps an edge to a parent in the adjacent unloaded range', () => {
  const mapping = buildIndexedRowMapping([])
  const first = indexedGraphRows([[0, childCommit]], mapping, new Map([[0, backendLayout[0]!]]))
  const second = indexedGraphRows([[1, rootCommit]], mapping, new Map([[1, backendLayout[1]!]]))
  expect(first).toHaveLength(1)
  expect(second).toHaveLength(1)
  expect(first[0]!.lane).toBe(0)
  expect(second[0]!.lane).toBe(0)
  expect(first[0]!.edges).toEqual([{ parentSha: rootCommit.sha, parentLane: 0, parentRow: 1 }])
  expect(countCommitGraphLanes([{ ...first[0]!, edges: [{ parentSha: rootCommit.sha, parentLane: 1, parentRow: 1 }] }])).toBe(2)
})

it('uses each HEAD lane across disjoint worktree groups', () => {
  const headA = { path: '/a', headOid: childCommit.sha, branchName: null, changeCount: 1, isCurrent: false }
  const headB = { path: '/b', headOid: childCommit.sha, branchName: null, changeCount: 1, isCurrent: false }
  const headC = { path: '/c', headOid: rootCommit.sha, branchName: null, changeCount: 1, isCurrent: false }
  const groups: WorktreeRowGroup[] = [
    { commitPosition: 0, worktrees: [headA, headB] },
    { commitPosition: 1, worktrees: [headC] },
  ]
  const mapping = buildIndexedRowMapping(groups)
  const rows = indexedGraphRows([[0, childCommit], [1, rootCommit]], mapping, indexedLayout)
  const wips = rows.filter(row => row.worktree)
  expect(wips).toHaveLength(3)
  const laneByPath = new Map(wips.map(row => [row.sha.slice('worktree:'.length), row.lane]))
  expect(laneByPath.get('/a')).toBe(rows.find(row => row.sha === childCommit.sha)?.lane)
  expect(laneByPath.get('/b')).toBe(rows.find(row => row.sha === childCommit.sha)?.lane)
  expect(laneByPath.get('/c')).toBe(rows.find(row => row.sha === rootCommit.sha)?.lane)
})
