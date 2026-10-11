import { FLOW_CANVAS } from '@/constants/flows'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

export interface FlowPoint { x: number; y: number }
export interface FlowRoute { id: string; points: FlowPoint[]; label: FlowPoint; back: boolean }
export interface FlowLayout { positions: Map<string, FlowPoint>; routes: FlowRoute[]; width: number; height: number }

const LABEL_HEIGHT = 18
const LABEL_GAP = 12
const LABEL_CHARACTER_WIDTH = 7
const LABEL_PADDING = 12
const LANE_GAP = 30
const CHANNEL_MARGIN = 28
const SWEEPS = 4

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
  const rowCount = Math.max(1, ...[...layers.values()].map(layer => layer.length))
  const rowStep = FLOW_CANVAS.nodeHeight + FLOW_CANVAS.nodeVerticalGap
  const columnStep = FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap
  const positions = new Map<string, FlowPoint>()
  for (const [rank, layer] of layers) layer.forEach((id, index) => positions.set(id, {
    x: FLOW_CANVAS.fitPadding + rank * columnStep,
    y: FLOW_CANVAS.fitPadding + (index + (rowCount - layer.length) / 2) * rowStep,
  }))
  const laidOut = { nodes: graph.nodes.map(node => ({ ...node, ...positions.get(node.id)! })), edges: graph.edges }
  const routed = routeFlow(laidOut, back)
  return { positions, ...routed }
}

export function routeFlow(graph: NodeCanvasGraph, knownBack = new Set<string>()): Omit<FlowLayout, 'positions'> {
  const nodes = new Map(graph.nodes.map(node => [node.id, node]))
  const bottom = Math.max(FLOW_CANVAS.nodeHeight, ...graph.nodes.map(node => node.y + FLOW_CANVAS.nodeHeight))
  const top = Math.min(0, ...graph.nodes.map(node => node.y))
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
    if (reverse) {
      const laneY = bottom + FLOW_CANVAS.fitPadding + backIndex * LANE_GAP
      const startX = start.x + CHANNEL_MARGIN + backIndex * CHANNEL_MARGIN
      const endX = end.x - CHANNEL_MARGIN - backIndex * CHANNEL_MARGIN
      points = [start, { x: startX, y: start.y }, { x: startX, y: laneY },
        { x: endX, y: laneY }, { x: endX, y: end.y }, end]
      label = { x: (startX + endX) / 2, y: laneY - LABEL_GAP }
      backIndex += 1
    } else {
      const entranceX = start.x + CHANNEL_MARGIN
      const exitX = end.x - CHANNEL_MARGIN
      const centerX = (entranceX + exitX) / 2
      const labelWidth = edge.label.length * LABEL_CHARACTER_WIDTH + LABEL_PADDING
      let labelY = start.y - LABEL_GAP + parallel * (LABEL_HEIGHT + LABEL_GAP)
      while (labelBoxes.some(box => Math.abs(centerX - box.x) < (labelWidth + box.width) / 2
        && Math.abs(labelY - box.y) < LABEL_HEIGHT + LABEL_GAP)) labelY += LABEL_HEIGHT + LABEL_GAP
      points = [start, { x: entranceX, y: start.y }, { x: entranceX, y: labelY },
        { x: exitX, y: labelY }, { x: exitX, y: end.y }, end]
      label = { x: centerX, y: labelY - FLOW_CANVAS.grid / 2 }
      labelBoxes.push({ x: centerX, y: labelY, width: labelWidth })
    }

    routes.push({ id: edge.id, points, label, back: reverse })
  }
  const width = Math.max(FLOW_CANVAS.nodeWidth, ...graph.nodes.map(node => node.x + FLOW_CANVAS.nodeWidth),
    ...routes.flatMap(route => route.points.map(point => point.x))) + FLOW_CANVAS.fitPadding
  const height = Math.max(bottom, ...routes.flatMap(route => route.points.map(point => point.y))) + FLOW_CANVAS.fitPadding
  return { routes, width, height: Math.max(height, top + FLOW_CANVAS.nodeHeight + FLOW_CANVAS.fitPadding) }
}
