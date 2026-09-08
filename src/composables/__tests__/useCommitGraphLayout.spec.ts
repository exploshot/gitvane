import { describe, expect, it } from 'vitest'

import { computeCommitGraphLayout, countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import type { CommitNode } from '@/types/generated/bindings'

function makeCommit(sha: string, parents: string[]): CommitNode {
  return {
    sha,
    parents,
    author: { name: 'Author', email: 'author@example.com', timestamp: 0, offsetMinutes: 0 },
    committer: { name: 'Author', email: 'author@example.com', timestamp: 0, offsetMinutes: 0 },
    summary: sha,
    body: null,
  }
}

describe('computeCommitGraphLayout', () => {
  it('returns an empty layout for an empty commit graph', () => {
    const layout = computeCommitGraphLayout([])
    expect(layout).toEqual([])
  })

  it('keeps a linear chain on a single lane', () => {
    const commits = [makeCommit('c3', ['c2']), makeCommit('c2', ['c1']), makeCommit('c1', [])]

    const layout = computeCommitGraphLayout(commits)
    expect(layout).toHaveLength(commits.length)

    expect(layout.every((row) => row.lane === 0)).toBe(true)
    expect(countCommitGraphLanes(layout)).toBe(1)
  })

  it('assigns distinct lanes across a fork and converges them at the merge base', () => {
    const commits = [
      makeCommit('M', ['A', 'B']),
      makeCommit('A', ['Root']),
      makeCommit('B', ['Root']),
      makeCommit('Root', []),
    ]

    const layout = computeCommitGraphLayout(commits)
    expect(layout).toHaveLength(commits.length)
    const laneOf = (sha: string) => layout.find((row) => row.sha === sha)?.lane

    expect(laneOf('A')).not.toBe(laneOf('B'))
    expect(countCommitGraphLanes(layout)).toBeGreaterThanOrEqual(2)

    const mergeRow = layout.find((row) => row.sha === 'M')
    expect(mergeRow?.edges).toHaveLength(commits[0]!.parents.length)
    expect(mergeRow?.edges.map((edge) => edge.parentSha).sort()).toEqual(['A', 'B'])

    const rootRow = layout.find((row) => row.sha === 'Root')
    const edgesIntoRoot = layout.flatMap((row) => row.edges).filter((edge) => edge.parentSha === 'Root')
    expect(edgesIntoRoot).toHaveLength(commits.filter((commit) => commit.parents.includes('Root')).length)
    expect(edgesIntoRoot.length).toBeGreaterThan(0)
    edgesIntoRoot.forEach((edge) => {
      expect(edge.parentLane).toBe(rootRow?.lane)
      expect(edge.parentRow).toBe(rootRow?.row)
    })
  })

  it('drops an edge to a parent outside the loaded commit window', () => {
    const commits = [makeCommit('tip', ['missing-ancestor'])]

    const layout = computeCommitGraphLayout(commits)
    expect(layout).toHaveLength(commits.length)

    expect(layout).toHaveLength(1)
    expect(layout[0]?.edges).toEqual([])
  })

  it('releases a lane reserved for a truncated tip instead of leaking it (NGG-158)', () => {
    const POPULATION = 500
    const commits = Array.from({ length: POPULATION }, (_unused, index) =>
      makeCommit(`tip-${index}`, [`missing-ancestor-${index}`]))

    const layout = computeCommitGraphLayout(commits)
    expect(layout).toHaveLength(POPULATION)

    const laneCount = countCommitGraphLanes(layout)
    expect(laneCount).toBeLessThan(POPULATION)
    expect(laneCount).toBeLessThanOrEqual(1)
  })
})
