import { describe, expect, it } from 'vitest'
import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { graphDisplayRows } from '@/composables/useGraphDisplayRows'
import { indexedGraphRows } from '@/composables/useIndexedGraphRows'

const trees = ['/one', '/two'].map(path => ({ path, headOid: childCommit.sha, branchName: 'feature', changeCount: 1, isCurrent: false }))

describe('WIP lanes in both graph renderers', () => {
  it('gives each worktree its own dashed lane branching from the shared HEAD', () => {
    const commits = [childCommit, rootCommit]
    const variants = [graphDisplayRows(commits, new Map(), trees).map(row => row.graph), indexedGraphRows(commits.map((node, i) => [i, node]), trees, null)]
    expect(variants).toHaveLength(2)
    for (const rows of variants) {
      expect(rows).toHaveLength(commits.length + trees.length)
      const head = rows.find(row => row.sha === childCommit.sha)!
      const wips = rows.filter(row => row.worktree)
      expect(wips).toHaveLength(trees.length)
      expect(new Set([...wips.map(row => row.lane), head.lane]).size).toBe(3)
      for (const wip of wips) expect(wip.edges).toEqual([{ parentSha: head.sha, parentRow: head.row, parentLane: head.lane }])
    }
  })

  it('keeps sparse index positions and never invents an edge to an unloaded HEAD', () => {
    const rows = indexedGraphRows([[700, rootCommit]], trees, null)
    expect(rows).toHaveLength(3)
    expect(rows.filter(row => row.worktree)).toHaveLength(2)
    expect(rows.filter(row => row.worktree).every(row => row.edges.length === 0)).toBe(true)
    expect(rows.find(row => row.sha === rootCommit.sha)?.row).toBe(702)
  })
})

it('does not push the primary commit lane into overflow when many worktrees exist', () => {
  const worktrees = Array.from({ length: 20 }, (_, index) => ({ ...trees[0]!, path: `/tree-${index}` }))
  const commits = [childCommit, rootCommit]
  const variants = [graphDisplayRows(commits, new Map(), worktrees).map(row => row.graph), indexedGraphRows(commits.map((node, i) => [i, node]), worktrees, null)]
  expect(variants).toHaveLength(2)
  for (const rows of variants) {
    expect(rows.filter(row => row.worktree)).toHaveLength(worktrees.length)
    expect(rows.find(row => row.sha === childCommit.sha)?.lane).toBe(0)
    expect(rows.find(row => row.sha === rootCommit.sha)?.lane).toBe(0)
  }
})
