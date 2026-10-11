import { FLOW_CANVAS, flowEdgeLabel } from '@/constants/flows'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

export interface FlowPoint { x: number; y: number }
export interface FlowRoute { id: string; points: FlowPoint[]; label: FlowPoint; back: boolean }
export interface FlowLayout { positions: Map<string, FlowPoint>; routes: FlowRoute[]; width: number; height: number }

const LABEL_GAP = 12
const LANE_GAP = 30
const CHANNEL_MARGIN = 28
const SWEEPS = 4

export function flowRoutePath(points: readonly { x: number; y: number }[] | undefined): string {
  if (points === undefined || points.length === 0) return ''
  const path = [`M ${points[0]!.x} ${points[0]!.y}`]
  for (let index = 1; index < points.length - 1; index += 1) {
    const previous = points[index - 1]!
    const corner = points[index]!
    const next = points[index + 1]!
    const approachLength = Math.hypot(corner.x - previous.x, corner.y - previous.y)
    const departureLength = Math.hypot(next.x - corner.x, next.y - corner.y)
    if (approachLength === 0 || departureLength === 0) continue
    const radius = Math.min(FLOW_CANVAS.edgeCornerRadius, approachLength / 2, departureLength / 2)
    const approach = { x: corner.x - (corner.x - previous.x) * radius / approachLength,
      y: corner.y - (corner.y - previous.y) * radius / approachLength }
    const departure = { x: corner.x + (next.x - corner.x) * radius / departureLength,
      y: corner.y + (next.y - corner.y) * radius / departureLength }
    path.push(`L ${approach.x} ${approach.y} Q ${corner.x} ${corner.y} ${departure.x} ${departure.y}`)
  }
  const last = points[points.length - 1]!
  path.push(`L ${last.x} ${last.y}`)
  return path.join(' ')
}

export function layoutFlow(graph: NodeCanvasGraph): FlowLayout {
  const ordered = [...graph.nodes]
  const ids = new Set(ordered.map(node => node.id))
  const adjacency = new Map(ordered.map(node => [node.id, graph.edges.filter(edge => edge.from === node.id && ids.has(edge.to)).map(edge => edge.to)]))
  const visited = new Set<string>()
  const active = new Set<string>()
  const back = new Set<string>()
  function visit(id: string): void {
    visited.add(id)
    active.add(id)
    for (const to of adjacency.get(id) ?? []) {
      if (active.has(to)) back.add(`${id}\u0000${to}`)
      else if (!visited.has(to)) visit(to)
    }
    active.delete(id)
  }
  for (const node of ordered) if (!visited.has(node.id)) visit(node.id)
  const ranks = new Map(ordered.map(node => [node.id, 0]))
  for (let pass = 0; pass < ordered.length; pass += 1) {
    let changed = false
    for (const edge of graph.edges) {
      if (back.has(`${edge.from}\u0000${edge.to}`)) continue
      const source = ranks.get(edge.from)
      const target = ranks.get(edge.to)
      if (source === undefined || target === undefined || target >= source + 1) continue
      ranks.set(edge.to, source + 1)
      changed = true
    }
    if (!changed) break
  }
  const layers = new Map<number, string[]>()
  for (const node of ordered) {
    const rank = ranks.get(node.id) ?? 0
    layers.set(rank, [...(layers.get(rank) ?? []), node.id])
  }
  const maxRank = Math.max(0, ...layers.keys())
  for (let sweep = 0; sweep < SWEEPS; sweep += 1) {
    for (const direction of [1, -1]) {
      for (let rank = direction === 1 ? 1 : maxRank - 1; rank >= 0 && rank <= maxRank; rank += direction) {
        const layer = layers.get(rank)
        const adjacent = layers.get(rank - direction)
        if (!layer || !adjacent) continue
        const index = new Map(adjacent.map((id, position) => [id, position]))
        const original = new Map(layer.map((id, position) => [id, position]))
        layer.sort((a, b) => {
          const score = (id: string): number => {
            const neighbours = graph.edges.flatMap(edge => edge.from === id && index.has(edge.to) ? [index.get(edge.to)!]
              : edge.to === id && index.has(edge.from) ? [index.get(edge.from)!] : [])
            return neighbours.length ? neighbours.reduce((sum, value) => sum + value, 0) / neighbours.length : (original.get(id) ?? 0)
          }
          return score(a) - score(b) || (original.get(a) ?? 0) - (original.get(b) ?? 0)
        })
      }
    }
  }
  const backRows = Math.max(1, back.size)
  const rowCount = Math.max(1, ...[...layers.values()].map(layer => layer.length))
  const rowStep = FLOW_CANVAS.nodeHeight + FLOW_CANVAS.nodeVerticalGap
  const columnStep = FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap
  const positions = new Map<string, FlowPoint>()
  for (const [rank, layer] of layers) layer.forEach((id, index) => positions.set(id, {
    x: FLOW_CANVAS.fitPadding + rank * columnStep,
    y: FLOW_CANVAS.fitPadding + backRows * LANE_GAP + (index + (rowCount - layer.length) / 2) * rowStep,
  }))
  const laidOut = { nodes: graph.nodes.map(node => ({ ...node, ...positions.get(node.id) })), edges: graph.edges }
  const routed = routeFlow(laidOut, back)
  return { positions, ...routed }
}

export function routeFlow(graph: NodeCanvasGraph, knownBack = new Set<string>()): Omit<FlowLayout, 'positions'> {
  const nodes = new Map(graph.nodes.map(node => [node.id, node]))
  const bottom = Math.max(FLOW_CANVAS.nodeHeight, ...graph.nodes.map(node => node.y + FLOW_CANVAS.nodeHeight))
  const top = graph.nodes.length === 0 ? 0 : Math.min(...graph.nodes.map(node => node.y))
  const pairs = new Map<string, number>()
  let backIndex = 0
  const routes: FlowRoute[] = []
  const labelBoxes: { x: number; y: number; width: number }[] = []
  for (const edge of graph.edges) {
    const source = nodes.get(edge.from)
    const target = nodes.get(edge.to)
    if (!source || !target) continue
    const portIndex = Math.max(0, source.outputs.findIndex(port => port.id === edge.port))
    const start = { x: source.x + FLOW_CANVAS.nodeWidth, y: source.y + FLOW_CANVAS.nodeHeight / 2
      + (portIndex - (source.outputs.length - 1) / 2) * FLOW_CANVAS.portOffset }
    const end = { x: target.x, y: target.y + FLOW_CANVAS.nodeHeight / 2 }
    const pair = `${edge.from}\u0000${edge.to}`
    const parallel = pairs.get(pair) ?? 0
    pairs.set(pair, parallel + 1)
    const intervening = graph.nodes.some(node => node.id !== source.id && node.id !== target.id
      && node.x < end.x && node.x + FLOW_CANVAS.nodeWidth > start.x
      && Math.min(start.y, end.y) < node.y + FLOW_CANVAS.nodeHeight
      && Math.max(start.y, end.y) > node.y)
    const reverse = knownBack.has(pair) || end.x <= start.x + CHANNEL_MARGIN * 2 || intervening
    let points: FlowPoint[]
    let label: FlowPoint
    const labelWidth = flowEdgeLabel(edge).length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding
    const overlaps = (x: number, y: number): boolean => graph.nodes.some(node =>
      x + labelWidth / 2 > node.x && x - labelWidth / 2 < node.x + FLOW_CANVAS.nodeWidth
      && y + CANVAS_EDGE_LABEL.height / 2 > node.y && y - CANVAS_EDGE_LABEL.height / 2 < node.y + FLOW_CANVAS.nodeHeight)
      || labelBoxes.some(box => Math.abs(x - box.x) < (labelWidth + box.width) / 2
        && Math.abs(y - box.y) < CANVAS_EDGE_LABEL.height + LABEL_GAP)
    if (reverse) {
      const laneY = Math.max(FLOW_CANVAS.fitPadding / 2, top - FLOW_CANVAS.fitPadding - backIndex * LANE_GAP)
      const startX = start.x + CHANNEL_MARGIN
      const endX = Math.max(FLOW_CANVAS.fitPadding / 2, end.x - CHANNEL_MARGIN)
      const centerX = (startX + endX) / 2
      let labelY = laneY - LABEL_GAP
      while (overlaps(centerX, labelY)) labelY -= CANVAS_EDGE_LABEL.height + LABEL_GAP
      points = [start, { x: startX, y: start.y }, { x: startX, y: laneY },
        { x: endX, y: laneY }, { x: endX, y: end.y }, end]
      label = { x: centerX, y: Math.max(CANVAS_EDGE_LABEL.height / 2, labelY) }
      backIndex += 1
    } else {
      const entranceX = start.x + CHANNEL_MARGIN
      const exitX = end.x - CHANNEL_MARGIN
      const centerX = (entranceX + exitX) / 2
      let laneY = (start.y + end.y) / 2 + parallel * LANE_GAP
      while (overlaps(centerX, laneY)) laneY += CANVAS_EDGE_LABEL.height + LABEL_GAP
      points = [start, { x: entranceX, y: start.y }, { x: entranceX, y: laneY },
        { x: exitX, y: laneY }, { x: exitX, y: end.y }, end]
      label = { x: centerX, y: laneY }
    }
    labelBoxes.push({ x: label.x, y: label.y, width: labelWidth })

    routes.push({ id: edge.id, points, label, back: reverse })
  }
  const width = Math.max(FLOW_CANVAS.nodeWidth, ...graph.nodes.map(node => node.x + FLOW_CANVAS.nodeWidth),
    ...routes.flatMap(route => route.points.map(point => point.x))) + FLOW_CANVAS.fitPadding
  const height = Math.max(bottom, ...routes.flatMap(route => route.points.map(point => point.y + CANVAS_EDGE_LABEL.height))) + FLOW_CANVAS.fitPadding
  return { routes, width, height: Math.max(height, top + FLOW_CANVAS.nodeHeight + FLOW_CANVAS.fitPadding) }
}
