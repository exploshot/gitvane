import { describe, expect, it } from 'vitest'
import { positionProgrammeGraph, programmeBlockingChain, programmeKeyboardTarget } from '@/composables/programmeGraphLayout'
import { PROGRAMME_GRAPH_COPY } from '@/constants/programmeGraph'
import { programmeGraph, programmeGraphEdge } from '@/tests/support/programmeGraphFixtures'

describe('programme graph geometry', () => {
  it('preserves backend lane order, typed edges and critical-path membership', () => {
    const graph = programmeGraph()
    graph.nodes.reverse()
    const layout = positionProgrammeGraph(graph)!
    expect(layout.bands.length).toBeGreaterThan(1)
    expect(layout.edges.length).toBeGreaterThan(1)
    expect(Object.keys(layout.nodes).length).toBeGreaterThan(1)
    expect(layout.bands.map((band) => band.lane)).toEqual(graph.lanes.map((lane) => lane.id))
    expect(layout.edges.map((edge) => [edge.id, edge.kind])).toEqual([...graph.blockingEdges, ...graph.relatesEdges].map((edge) => [edge.id, edge.kind]))
    expect(layout.edges.filter((edge) => edge.critical).map((edge) => edge.id)).toEqual(graph.criticalPath!.edgeIds)
    expect(Object.keys(layout.nodes).sort()).toEqual(graph.nodes.map((node) => node.id).sort())
  })

  it('keeps blocking edges forward and every node inside its lane', () => {
    const graph = programmeGraph()
    const layout = positionProgrammeGraph(graph)!
    const blocking = layout.edges.filter((edge) => edge.kind !== 'relates')
    const nodes = Object.values(layout.nodes)
    expect(blocking.length).toBeGreaterThan(1)
    expect(nodes.length).toBeGreaterThan(1)
    expect(layout.bands.length).toBeGreaterThan(0)
    for (const edge of blocking) expect(layout.nodes[edge.to]!.col).toBeGreaterThan(layout.nodes[edge.from]!.col)
    for (const node of nodes) {
      const band = layout.bands[node.band]!
      expect(node.x).toBeGreaterThanOrEqual(band.x)
      expect(node.x + node.w).toBeLessThanOrEqual(band.x + band.width)
      expect(node.y).toBeGreaterThanOrEqual(band.y)
      expect(node.y + node.h).toBeLessThanOrEqual(band.y + band.height)
    }
  })

  it('uses opaque identity safely even when display keys collide or identities name object properties', () => {
    const graph = programmeGraph()
    graph.nodes[0]!.id = '__proto__'
    for (const edge of graph.blockingEdges) if (edge.fromPrId === 'a') edge.fromPrId = '__proto__'
    const layout = positionProgrammeGraph(graph)!
    expect(Object.keys(layout.nodes).length).toBeGreaterThan(1)
    expect(Object.hasOwn(layout.nodes, '__proto__')).toBe(true)
    expect(layout.nodes.__proto__!.w).toBeGreaterThan(0)
    expect(layout.nodes.d).toBeDefined()
    expect(layout.edges.find((edge) => edge.id === 'ab')!.from).toBe('__proto__')
  })

  it('follows the full upstream and downstream blocking chain without unrelated siblings or relates edges', () => {
    const chain = programmeBlockingChain(programmeGraph(), 'b')
    expect(chain.size).toBeGreaterThan(1)
    expect([...chain].sort()).toEqual(['a', 'b', 'c'])
  })

  it('follows incoming, outgoing and vertically connected nodes for keyboard navigation', () => {
    const graph = programmeGraph()
    const layout = positionProgrammeGraph(graph)!
    expect(programmeKeyboardTarget(graph, layout, 'b', 'ArrowLeft')).toBe('a')
    expect(programmeKeyboardTarget(graph, layout, 'b', 'ArrowRight')).toBe('c')
    expect(programmeKeyboardTarget(graph, layout, 'b', 'ArrowDown')).toBe('c')
    expect(programmeKeyboardTarget(graph, layout, 'c', 'ArrowUp')).toBe('b')
    expect(programmeKeyboardTarget(graph, layout, 'b', 'ArrowUp')).toBeNull()
  })

  it('does not attempt layout for a reported blocking cycle', () => {
    const graph = programmeGraph()
    graph.blockingEdges.push(programmeGraphEdge('ba', 'b', 'a', 'stack'))
    graph.blockingCycle = { edgeIds: ['ab', 'ba'] }
    expect(positionProgrammeGraph(graph)).toBeNull()
  })

  it('rejects an unreported blocking cycle rather than cutting an edge', () => {
    const graph = programmeGraph()
    graph.blockingEdges.push(programmeGraphEdge('ba', 'b', 'a', 'stack'))
    expect(() => positionProgrammeGraph(graph)).toThrow(PROGRAMME_GRAPH_COPY.invalidGraph)
  })

  it('rejects missing endpoints, duplicate identities and invalid critical-path references', () => {
    const missing = programmeGraph()
    missing.blockingEdges[0]!.fromPrId = 'missing'
    expect(() => positionProgrammeGraph(missing)).toThrow(PROGRAMME_GRAPH_COPY.invalidGraph)
    const duplicate = programmeGraph()
    duplicate.nodes.push(duplicate.nodes[0]!)
    expect(() => positionProgrammeGraph(duplicate)).toThrow(PROGRAMME_GRAPH_COPY.invalidGraph)
    const critical = programmeGraph()
    critical.criticalPath!.edgeIds = ['missing']
    expect(() => positionProgrammeGraph(critical)).toThrow(PROGRAMME_GRAPH_COPY.invalidGraph)
  })

  it('rejects invalid cycle references before any endpoint is rendered', () => {
    const graph = programmeGraph()
    graph.blockingCycle = { edgeIds: ['missing'] }
    expect(() => positionProgrammeGraph(graph)).toThrow(PROGRAMME_GRAPH_COPY.invalidGraph)
  })
})
