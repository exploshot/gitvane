import { describe, expect, it } from 'vitest'

import { isStackPreview, isStackPreviewEdge } from '@/composables/useStackPlan'
import {
  computeStackPreviewGraph,
  STACK_GRAPH_SIDES,
  stackPreviewGraphEdgesFor,
  stackPreviewHasGraph,
} from '@/composables/useStackPreviewGraph'
import type { StackPreviewGraph, StackPreviewGraphSide } from '@/composables/useStackPreviewGraph'
import { diamondPreviewAllVerdicts, stackNodePreview, stackPreviewFixture } from '@/tests/support/stackFixtures'
import type { StackPreview } from '@/types/generated/bindings'

const preview = (): StackPreview => diamondPreviewAllVerdicts()
const STACK_ANCESTRY_SIZE_BOUND = 12_000

function graphFor(side: StackPreviewGraphSide, source: StackPreview = preview()): StackPreviewGraph {
  return computeStackPreviewGraph(side, stackPreviewGraphEdgesFor(source, side), source.nodes)
}

function nodeFor(graph: StackPreviewGraph, branchName: string) {
  const node = graph.nodes.find((candidate) => candidate.branchName === branchName)
  expect(node).toBeDefined()
  if (node === undefined) throw new Error(branchName)
  return node
}

function primaryEdgeOf(edges: readonly { childBranch: string; parentBranch: string }[], childBranch: string) {
  const found = edges.find((edge) => edge.childBranch === childBranch)
  expect(found).toBeDefined()
  if (found === undefined) throw new Error(childBranch)
  return found
}

describe('computeStackPreviewGraph', () => {
  it('draws every branch the preview names, edge endpoints and verdict-only nodes alike', () => {
    const source = preview()
    const edges = stackPreviewGraphEdgesFor(source, 'after')
    const edgeBranches = new Set(edges.flatMap((edge) => [edge.childBranch, edge.parentBranch]))
    const verdictBranches = new Set(source.nodes.map((node) => node.branchName))
    const expected = new Set([...edgeBranches, ...verdictBranches])
    expect(edges.length).toBeGreaterThan(1)
    expect(verdictBranches.size).toBeGreaterThan(1)
    expect(expected.size).toBeGreaterThan(edgeBranches.size)

    const graph = graphFor('after', source)
    expect(graph.nodes).toHaveLength(expected.size)
    expect(graph.edges).toHaveLength(edges.length)
    expect(new Set(graph.nodes.map((node) => node.branchName))).toEqual(expected)
  })

  it('gives each node the verdict the preview rendered for that branch', () => {
    const source = preview()
    expect(source.nodes.length).toBeGreaterThan(1)
    const graph = graphFor('after', source)
    expect(graph.nodes.length).toBeGreaterThan(source.nodes.length - 1)
    source.nodes.forEach((node) => {
      expect(nodeFor(graph, node.branchName).verdict).toBe(node.verdict)
    })
  })

  it('draws a node whose child oid is null as unresolved instead of dropping it', () => {
    const source = preview()
    const unresolvedEdges = stackPreviewGraphEdgesFor(source, 'after').filter((edge) => edge.childOid === null)
    expect(unresolvedEdges.length).toBeGreaterThan(0)
    const before = graphFor('before', source)
    const after = graphFor('after', source)

    unresolvedEdges.forEach((edge) => {
      expect(nodeFor(after, edge.childBranch).unresolved).toBe(true)
      expect(nodeFor(before, edge.childBranch).unresolved).toBe(false)
    })
    const resolvedAfter = after.nodes.filter((node) => !node.unresolved)
    expect(resolvedAfter.length).toBeGreaterThan(0)
  })

  it('treats a branch the edges never name as unresolved and a parent-only base as resolved', () => {
    const source = preview()
    const edges = stackPreviewGraphEdgesFor(source, 'after')
    const children = new Set(edges.map((edge) => edge.childBranch))
    const parents = new Set(edges.map((edge) => edge.parentBranch))
    const detached = source.nodes.map((node) => node.branchName).filter((name) => !children.has(name) && !parents.has(name))
    const baseOnly = [...parents].filter((name) => !children.has(name))
    expect(detached.length).toBeGreaterThan(0)
    expect(baseOnly.length).toBeGreaterThan(0)

    const graph = graphFor('after', source)
    detached.forEach((name) => { expect(nodeFor(graph, name).unresolved).toBe(true) })
    baseOnly.forEach((name) => { expect(nodeFor(graph, name).unresolved).toBe(false) })
  })

  it('keeps the secondary parent as a non-primary edge of its own', () => {
    const source = preview()
    const graph = graphFor('after', source)
    const joins = graph.edges.filter((edge) => !edge.primary)
    const parentEdges = graph.edges.filter((edge) => edge.primary)
    expect(graph.edges.length).toBeGreaterThan(1)
    expect(joins.length).toBeGreaterThan(0)
    expect(parentEdges.length).toBeGreaterThan(0)
    joins.forEach((join) => {
      expect(parentEdges.some((edge) => edge.childBranch === join.childBranch)).toBe(true)
      expect(primaryEdgeOf(parentEdges, join.childBranch).parentBranch).not.toBe(join.parentBranch)
    })
  })

  it('sinks a child below every parent it has, join parents included', () => {
    const source = preview()
    const graph = graphFor('after', source)
    expect(graph.edges.length).toBeGreaterThan(1)
    graph.edges.forEach((edge) => {
      expect(nodeFor(graph, edge.childBranch).depth).toBeGreaterThan(nodeFor(graph, edge.parentBranch).depth)
      expect(nodeFor(graph, edge.childBranch).y).toBeGreaterThan(nodeFor(graph, edge.parentBranch).y)
    })
  })

  it('computes identical geometry from the same edges in any array order', () => {
    const source = preview()
    const shuffled: StackPreview = {
      ...source,
      nodes: [...source.nodes].reverse(),
      beforeEdges: [...source.beforeEdges].reverse(),
      afterEdges: [...source.afterEdges].reverse(),
    }
    expect(shuffled.afterEdges.length).toBeGreaterThan(1)
    expect(shuffled.afterEdges).not.toEqual(source.afterEdges)

    STACK_GRAPH_SIDES.forEach((side) => {
      const once = graphFor(side, source)
      const twice = graphFor(side, shuffled)
      expect(once.nodes.length).toBeGreaterThan(1)
      expect(twice).toEqual(once)
    })
  })

  it('sizes the canvas around the widest lane and the deepest row', () => {
    const graph = graphFor('after')
    const widest = Math.max(...graph.nodes.map((node) => node.lane))
    const deepest = Math.max(...graph.nodes.map((node) => node.depth))
    expect(graph.nodes.length).toBeGreaterThan(1)
    expect(deepest).toBeGreaterThan(0)
    graph.nodes.forEach((node) => {
      expect(node.x).toBeLessThan(graph.width)
      expect(node.y).toBeLessThan(graph.height)
    })
    expect(widest).toBeGreaterThanOrEqual(0)
  })

  it('reports a preview with no edges as having no graph', () => {
    const empty = stackPreviewFixture('stack-empty', [])
    expect(empty.beforeEdges).toHaveLength(0)
    expect(empty.afterEdges).toHaveLength(0)
    expect(stackPreviewHasGraph(empty)).toBe(false)
    expect(stackPreviewHasGraph(preview())).toBe(true)
    expect(graphFor('after', empty).nodes).toHaveLength(0)
  })

  it('lays out a single-node preview without inventing lanes', () => {
    const single = stackPreviewFixture('stack-linear', [stackNodePreview('feature/a', 'clean')])
    expect(single.afterEdges).toHaveLength(1)
    const graph = graphFor('after', single)
    expect(graph.nodes).toHaveLength(2)
    expect(nodeFor(graph, 'main').depth).toBe(0)
    expect(nodeFor(graph, 'feature/a').depth).toBe(1)
  })

  it('computes ancestry deeper than the call stack', () => {
    const fixture = stackPreviewFixture('deep-stack', [stackNodePreview('seed', 'clean')])
    const edges: typeof fixture.afterEdges = []
    const nodes = Array.from({ length: STACK_ANCESTRY_SIZE_BOUND }, (_, index) => {
      const childNumber = STACK_ANCESTRY_SIZE_BOUND - index - 1
      const parentNumber = childNumber + 1
      const childBranch = `node-${String(childNumber).padStart(5, '0')}`
      const parentBranch = `node-${String(parentNumber).padStart(5, '0')}`
      edges.push({ childBranch, parentBranch, primary: true, childOid: null })
      return stackNodePreview(childBranch, 'clean')
    })
    const deepestBranch = `node-${String(0).padStart(5, '0')}`

    const graph = computeStackPreviewGraph('after', edges, nodes)
    expect(graph.nodes.length).toBeGreaterThan(1)
    expect(nodeFor(graph, deepestBranch).depth).toBe(STACK_ANCESTRY_SIZE_BOUND)
  })
})

describe('isStackPreviewEdge', () => {
  it('rejects an edge payload the backend could never have sent', () => {
    const source = preview()
    expect(source.afterEdges.length).toBeGreaterThan(1)
    expect(source.afterEdges.every(isStackPreviewEdge)).toBe(true)
    expect(isStackPreviewEdge({ childBranch: 'a', parentBranch: 'b', primary: true, childOid: null })).toBe(true)
    expect(isStackPreviewEdge({ childBranch: 'a', parentBranch: 'b', primary: 'yes', childOid: null })).toBe(false)
    expect(isStackPreviewEdge({ childBranch: 'a', parentBranch: 'b', primary: true })).toBe(false)
    expect(isStackPreviewEdge({ childBranch: 'a', parentBranch: 'b', primary: true, childOid: 7 })).toBe(false)
    expect(isStackPreviewEdge(null)).toBe(false)
  })

  it('refuses a preview whose edge arrays are missing or malformed', () => {
    const source = preview()
    expect(isStackPreview(source)).toBe(true)
    expect(isStackPreview({ ...source, beforeEdges: undefined })).toBe(false)
    expect(isStackPreview({ ...source, afterEdges: 'edges' })).toBe(false)
    expect(isStackPreview({ ...source, afterEdges: [{ childBranch: 'a', parentBranch: 'b' }] })).toBe(false)
  })
})
