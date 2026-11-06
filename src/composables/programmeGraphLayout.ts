import { layoutGraph, type GraphLayout } from '@/composables/programmeGraphGeometry.mjs'
import { PROGRAMME_GRAPH_COPY } from '@/constants/programmeGraph'
import type { ProgrammeGraphSnapshot } from '@/types/generated/bindings'

export type { GraphLayout, NodePosition, RoutedEdge } from '@/composables/programmeGraphGeometry.mjs'

const NODE_KEY_PREFIX = 'pr:'

export function positionProgrammeGraph(graph: ProgrammeGraphSnapshot): GraphLayout | null {
  const ids = new Set(graph.nodes.map((node) => node.id))
  const lanes = new Set(graph.lanes.map((lane) => lane.id))
  const edges = [...graph.blockingEdges, ...graph.relatesEdges]
  const edgeIds = new Set(edges.map((edge) => edge.id))
  if (ids.size !== graph.nodes.length || lanes.size !== graph.lanes.length || edgeIds.size !== edges.length
    || graph.nodes.some((node) => !node.id || !lanes.has(node.groupId))
    || edges.some((edge) => !ids.has(edge.fromPrId) || !ids.has(edge.toPrId) || edge.fromPrId === edge.toPrId)
    || graph.blockingEdges.some((edge) => edge.kind === 'relates')
    || graph.relatesEdges.some((edge) => edge.kind !== 'relates')) {
    throw new Error(PROGRAMME_GRAPH_COPY.invalidGraph)
  }
  const critical = graph.criticalPath
  if (critical !== null && (critical.prIds.some((id) => !ids.has(id))
    || critical.edgeIds.some((id) => !edgeIds.has(id))
    || critical.unknownMinutePrIds.some((id) => !ids.has(id)))) {
    throw new Error(PROGRAMME_GRAPH_COPY.invalidGraph)
  }
  if (graph.blockingCycle !== null) {
    if (graph.blockingCycle.edgeIds.length === 0 || graph.blockingCycle.edgeIds.some((id) => !graph.blockingEdges.some((edge) => edge.id === id))) {
      throw new Error(PROGRAMME_GRAPH_COPY.invalidGraph)
    }
    return null
  }
  const criticalEdges = new Set(critical?.edgeIds)
  const orderedNodes = graph.lanes.flatMap((lane) => graph.nodes.filter((node) => node.groupId === lane.id))
  const layout = layoutGraph({
    nodes: orderedNodes.map((node) => ({ key: `${NODE_KEY_PREFIX}${node.id}`, group: node.groupId })),
    edges: edges.map((edge) => ({
      id: edge.id,
      from: `${NODE_KEY_PREFIX}${edge.fromPrId}`,
      to: `${NODE_KEY_PREFIX}${edge.toPrId}`,
      kind: edge.kind,
      critical: criticalEdges.has(edge.id),
    })),
  })
  if ('type' in layout) throw new Error(PROGRAMME_GRAPH_COPY.invalidGraph)
  return {
    ...layout,
    nodes: Object.fromEntries(Object.entries(layout.nodes).map(([id, position]) => [id.slice(NODE_KEY_PREFIX.length), position])),
    edges: layout.edges.map((edge) => ({ ...edge, from: edge.from.slice(NODE_KEY_PREFIX.length), to: edge.to.slice(NODE_KEY_PREFIX.length) })),
  }
}

export function programmeBlockingChain(graph: ProgrammeGraphSnapshot, id: string | null): Set<string> {
  if (id === null) return new Set()
  if (!graph.nodes.some((node) => node.id === id)) throw new Error(PROGRAMME_GRAPH_COPY.invalidGraph)
  const chain = new Set([id])
  for (const direction of ['upstream', 'downstream'] as const) {
    const visited = new Set<string>()
    const pending = [id]
    while (pending.length > 0) {
      const current = pending.pop()
      if (current === undefined) throw new Error(PROGRAMME_GRAPH_COPY.invalidGraph)
      if (visited.has(current)) continue
      visited.add(current)
      for (const edge of graph.blockingEdges) {
        const source = direction === 'upstream' ? edge.toPrId : edge.fromPrId
        const target = direction === 'upstream' ? edge.fromPrId : edge.toPrId
        if (source === current) {
          chain.add(target)
          pending.push(target)
        }
      }
    }
  }
  return chain
}

export function programmeLayoutSignature(layout: GraphLayout): string {
  const nodes = Object.entries(layout.nodes).sort(([left], [right]) => left.localeCompare(right))
  return JSON.stringify([layout.width, layout.height, nodes])
}

export function programmeKeyboardTarget(graph: ProgrammeGraphSnapshot, layout: GraphLayout, id: string, key: string): string | null {
  const origin = layout.nodes[id]
  if (origin === undefined) throw new Error(PROGRAMME_GRAPH_COPY.invalidGraph)
  const connected = [...graph.blockingEdges, ...graph.relatesEdges].flatMap((edge) => {
    if (key === 'ArrowLeft') return edge.toPrId === id ? [edge.fromPrId] : []
    if (key === 'ArrowRight') return edge.fromPrId === id ? [edge.toPrId] : []
    return edge.toPrId === id ? [edge.fromPrId] : edge.fromPrId === id ? [edge.toPrId] : []
  })
  const candidates = [...new Set(connected)].map((candidate) => {
    const position = layout.nodes[candidate]
    if (position === undefined) throw new Error(PROGRAMME_GRAPH_COPY.invalidGraph)
    return { id: candidate, position }
  }).filter(({ position }) => key === 'ArrowUp' ? position.y < origin.y : key === 'ArrowDown' ? position.y > origin.y : true)
  candidates.sort((left, right) => Math.abs(left.position.y - origin.y) - Math.abs(right.position.y - origin.y)
    || Math.abs(left.position.x - origin.x) - Math.abs(right.position.x - origin.x)
    || left.id.localeCompare(right.id))
  return candidates[0]?.id ?? null
}
