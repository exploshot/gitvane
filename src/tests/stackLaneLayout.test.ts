import { describe, expect, it } from 'vitest'
import { computeStackLaneLayout } from '@/composables/stackLaneLayout'
import type { Stack } from '@/types/generated/bindings'

function tree(edges: [string, string, boolean?][]): Pick<Stack, 'nodes' | 'edges' | 'trunkBranch' | 'nativeChainOverrides'> {
  return {
    trunkBranch: 'main',
    nativeChainOverrides: [],
    nodes: [...new Set(edges.map(([child]) => child))].map((branchName) => ({ branchName, tipOid: branchName, providerBinding: null })),
    edges: edges.map(([childBranch, parentBranch, primary = true]) => ({ childBranch, parentBranch, primary, forkOid: parentBranch })),
  }
}

const fork = tree([['a', 'main'], ['b', 'a'], ['c', 'a'], ['d', 'b'], ['e', 'main']])

describe('computeStackLaneLayout', () => {
  it('places every primary child above its parent in postorder and retains restack steps', () => {
    const layout = computeStackLaneLayout(fork)
    expect(layout.rows.map((row) => row.branchName)).toEqual(['d', 'b', 'c', 'a', 'e', 'main'])
    expect(layout.rows.map((row) => row.step)).toEqual([3, 2, 4, 1, 5, null])
    expect(layout.edges).toHaveLength(5)
    layout.edges.forEach((edge) => expect(edge.childRow).toBeLessThan(edge.parentRow))
  })

  it('draws excluded branches and parents without turning them into importable nodes', () => {
    const layout = computeStackLaneLayout(fork, new Set(), [
      { branchName: 'bad-fork', parentBranch: 'a', reason: 'forkNotAncestor' },
      { branchName: 'blocked-child', parentBranch: 'bad-fork', reason: 'parentMissing' },
      { branchName: 'missing-parent', parentBranch: 'unknown', reason: 'parentMissing' },
    ])
    expect(layout.rows).toHaveLength(fork.nodes.length + 5)
    const edge = layout.edges.find((entry) => entry.childBranch === 'bad-fork')
    expect(edge?.parentBranch).toBe('a')
    expect(edge?.childRow).toBeLessThan(edge!.parentRow)
    expect(layout.rows.find((row) => row.branchName === 'bad-fork')).toMatchObject({ node: null, step: null, parentBranch: 'a' })
    expect(layout.edges.find((entry) => entry.childBranch === 'blocked-child')?.parentBranch).toBe('bad-fork')
    expect(layout.edges.find((entry) => entry.childBranch === 'missing-parent')?.parentBranch).toBe('unknown')
  })

  it('keeps excluded cyclic topology visible as dashed review edges without accepting the cycle', () => {
    const layout = computeStackLaneLayout(fork, new Set(), [
      { branchName: 'x', parentBranch: 'y', reason: 'shapeUnsupported' },
      { branchName: 'y', parentBranch: 'x', reason: 'shapeUnsupported' },
    ])
    expect(layout.rows).toHaveLength(fork.nodes.length + 3)
    expect(layout.edges.filter((edge) => ['x', 'y'].includes(edge.childBranch))).toHaveLength(2)
  })

  it('deduplicates archived records and keeps conflicting excluded edges out of the primary tree', () => {
    const layout = computeStackLaneLayout(fork, new Set(), [
      { branchName: 'a', parentBranch: 'main', reason: 'branchArchived' },
      { branchName: 'a', parentBranch: 'e', reason: 'branchArchived' },
      { branchName: 'old', parentBranch: 'a', reason: 'branchArchived' },
      { branchName: 'old', parentBranch: 'a', reason: 'branchArchived' },
    ])
    expect(layout.rows).toHaveLength(fork.nodes.length + 2)
    expect(layout.edges.filter((edge) => edge.childBranch === 'old')).toHaveLength(1)
    expect(layout.edges.filter((edge) => edge.childBranch === 'a')).toHaveLength(2)
    expect(layout.edges.find((edge) => edge.childBranch === 'a' && edge.parentBranch === 'e')?.primary).toBe(false)
  })

  it('always puts the trunk in the bottom row', () => {
    const layout = computeStackLaneLayout(fork)
    expect(layout.rows).toHaveLength(fork.nodes.length + 1)
    expect(layout.rows.at(-1)?.branchName).toBe('main')
    expect(layout.rows.at(-1)?.lane).toBe(0)
  })

  it('continues first children and reserves the lowest free lane over fork intervals', () => {
    const layout = computeStackLaneLayout(fork)
    expect(Object.fromEntries(layout.rows.map((row) => [row.branchName, row.lane])))
      .toEqual({ d: 0, b: 0, c: 1, a: 0, e: 1, main: 0 })
    const fanout = computeStackLaneLayout(tree([['a', 'main'], ['b', 'a'], ['c', 'a'], ['d', 'a']]))
    expect(fanout.rows.map((row) => row.lane)).toEqual([0, 1, 2, 0, 0])
  })

  it('continues the overridden native child without changing rows or restack steps', () => {
    const original = computeStackLaneLayout(fork)
    const layout = computeStackLaneLayout({ ...fork, nativeChainOverrides: [{ forkBranch: 'a', nativeChildBranch: 'c' }] })
    expect(layout.rows.map(({ branchName, step }) => ({ branchName, step })))
      .toEqual(original.rows.map(({ branchName, step }) => ({ branchName, step })))
    expect(Object.fromEntries(layout.rows.map((row) => [row.branchName, row.lane])))
      .toEqual({ d: 1, b: 1, c: 0, a: 0, e: 1, main: 0 })
  })

  it('does not continue a secondary or unrelated child named by a rejected override', () => {
    const stack = tree([['a', 'main'], ['b', 'a'], ['c', 'a'], ['join', 'b'], ['join', 'c', false]])
    const original = computeStackLaneLayout(stack)
    const layout = computeStackLaneLayout({ ...stack, nativeChainOverrides: [
      { forkBranch: 'a', nativeChildBranch: 'join' },
      { forkBranch: 'c', nativeChildBranch: 'join' },
    ] })
    expect(layout).toEqual(original)
  })

  it('routes secondary parents through their own free lane with normalized intervals', () => {
    const layout = computeStackLaneLayout(tree([['a', 'main'], ['b', 'a'], ['join', 'b'], ['c', 'a'], ['join', 'c', false]]))
    const secondary = layout.edges.filter((edge) => !edge.primary)
    expect(secondary).toHaveLength(1)
    expect(secondary[0]).toMatchObject({ childBranch: 'join', parentBranch: 'c', lane: 2 })
    const reverse = computeStackLaneLayout(tree([['a', 'main'], ['b', 'a'], ['c', 'a'], ['join', 'c'], ['join', 'b', false]]))
    expect(reverse.edges.find((edge) => !edge.primary)).toMatchObject({ lane: 2 })
  })

  it('numbers joins after both parents while retaining primary postorder rows', () => {
    const layout = computeStackLaneLayout(tree([['a', 'main'], ['b', 'a'], ['join', 'b'], ['c', 'a'], ['join', 'c', false]]))
    expect(layout.rows.map((row) => row.branchName)).toEqual(['join', 'b', 'c', 'a', 'main'])
    expect(layout.rows.map((row) => row.step)).toEqual([4, 2, 3, 1, null])
    const steps = new Map(layout.rows.map((row) => [row.branchName, row.step]))
    expect(layout.edges).toHaveLength(5)
    const dependencies = layout.edges.filter((edge) => edge.parentBranch !== 'main')
    expect(dependencies).toHaveLength(4)
    dependencies.forEach((edge) => {
      expect(steps.get(edge.parentBranch)).toBeLessThan(steps.get(edge.childBranch) as number)
    })
  })

  it('folds descendants into the parent row without changing step numbers', () => {
    const layout = computeStackLaneLayout(fork, new Set(['a']))
    expect(layout.rows.map((row) => row.branchName)).toEqual(['a', 'e', 'main'])
    expect(layout.rows[0]).toMatchObject({ collapsed: true, descendantCount: 3, step: 1 })
    expect(layout.rows[1]?.step).toBe(5)
    expect(layout.edges).toHaveLength(2)
  })

  it('uses primary edge order even when the node collection is shuffled', () => {
    const layout = computeStackLaneLayout({ ...fork, nodes: [...fork.nodes].reverse() })
    expect(layout.rows.map((row) => row.branchName)).toEqual(['d', 'b', 'c', 'a', 'e', 'main'])
    expect(layout.rows.map((row) => row.step)).toEqual([4, 3, 5, 2, 1, null])
  })

  it('keeps orphan subtrees visible without inventing a trunk relationship', () => {
    const layout = computeStackLaneLayout(tree([['a', 'main'], ['orphan', 'missing'], ['child', 'orphan']]), new Set(['main']))
    expect(layout.rows.map((row) => row.branchName)).toEqual(['child', 'orphan', 'main'])
    expect(layout.rows.find((row) => row.branchName === 'orphan')?.parentBranch).toBe('missing')
    expect(layout.edges).toHaveLength(1)
    expect(layout.edges[0]).toMatchObject({ childBranch: 'child', parentBranch: 'orphan' })
  })

  it('rejects primary cycles instead of silently losing branches', () => {
    expect(() => computeStackLaneLayout(tree([['a', 'b'], ['b', 'a']]))).toThrow()
  })
})
