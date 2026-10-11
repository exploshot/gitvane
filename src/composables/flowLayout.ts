import { FLOW_CANVAS, FLOW_COPY } from '@/constants/flows'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import type { NodeCanvasGraph, NodeCanvasNode } from '@/types/nodeCanvas'

export interface FlowPoint { x: number; y: number }
export interface FlowRoute { id: string; points: FlowPoint[]; label: FlowPoint; back: boolean }
export interface FlowLayout { positions: Map<string, FlowPoint>; routes: FlowRoute[]; bounds: { left: number; top: number; width: number; height: number }; width: number; height: number }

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

const BRANCH_OUTCOMES = new Set(['failed', 'changes_needed', 'retry', 'exhausted'])
const SUCCESS_OUTCOMES = ['received', 'completed', 'accepted', 'passed']

export function flowEntryNode(graph: NodeCanvasGraph): NodeCanvasNode | undefined {
  const incoming = new Set(graph.edges.filter(edge => !BRANCH_OUTCOMES.has(edge.port)).map(edge => edge.to))
  return graph.nodes.find(node => node.subtitle === 'package.received')
    ?? graph.nodes.find(node => !incoming.has(node.id)) ?? graph.nodes[0]
}

export function flowNodeHeight(node: NodeCanvasNode): number {
  return Math.max(FLOW_CANVAS.nodeHeight,
    FLOW_CANVAS.nodeOutputTop + Math.max(0, node.outputs.length - 1) * FLOW_CANVAS.nodeOutputPitch
      + FLOW_CANVAS.nodeBottomPadding)
}

export function flowPortOffset(node: NodeCanvasNode, index: number): number {
  return FLOW_CANVAS.nodeOutputTop + index * FLOW_CANVAS.nodeOutputPitch - flowNodeHeight(node) / 2
}

export function layoutFlow(graph: NodeCanvasGraph): FlowLayout {
  const positions = new Map<string, FlowPoint>()
  const start = flowEntryNode(graph)
  const main: string[] = []
  let current = start?.id
  const seen = new Set<string>()
  while (current !== undefined && !seen.has(current)) {
    main.push(current)
    seen.add(current)
    const source = current
    const next = graph.edges.find(edge => edge.from === source && SUCCESS_OUTCOMES.includes(edge.port))?.to
    const target = graph.nodes.find(node => node.id === next)
    current = target?.subtitle === 'delivery.cleanup' && target.label !== FLOW_COPY.doneNode ? undefined : next
  }
  const columns = new Map(main.map((id, index) => [id, index]))
  const step = FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap
  for (const [id, column] of columns) positions.set(id, {
    x: FLOW_CANVAS.fitPadding + column * step, y: FLOW_CANVAS.mainRowY,
  })
  const branches = graph.nodes.filter(node => !positions.has(node.id))
  for (const node of branches) {
    const incoming = graph.edges.find(edge => edge.to === node.id && positions.has(edge.from))
    const sourcePosition = incoming === undefined ? undefined : positions.get(incoming.from)
    const sourceColumn = sourcePosition === undefined ? 0 : Math.round((sourcePosition.x - FLOW_CANVAS.fitPadding) / step)
    const column = Math.min(Math.max(0, main.length - 1), sourceColumn)
    const lower = node.subtitle === 'control.attention' || node.subtitle === 'delivery.cleanup'
    const x = FLOW_CANVAS.fitPadding + column * step
    let y = lower ? FLOW_CANVAS.lowerRowY : FLOW_CANVAS.upperRowY
    while (graph.nodes.some(other => {
      const point = positions.get(other.id)
      return point !== undefined && point.x === x
        && y < point.y + flowNodeHeight(other) && y + flowNodeHeight(node) > point.y
    })) {
      y += flowNodeHeight(node) + FLOW_CANVAS.nodeVerticalGap
    }
    positions.set(node.id, {
      x, y,
    })
  }
  const laidOut = { nodes: graph.nodes.map(node => ({ ...node, ...positions.get(node.id) })), edges: graph.edges }
  return { positions, ...routeFlow(laidOut) }
}

export function routeFlow(graph: NodeCanvasGraph): Omit<FlowLayout, 'positions'> {
  const nodes = new Map(graph.nodes.map(node => [node.id, node]))
  const routes: FlowRoute[] = []
  const labels: { x: number; y: number; width: number }[] = []
  let upperLanes = 0
  let lowerLanes = 0
  const overlaps = (x: number, y: number, width: number): boolean => graph.nodes.some(node =>
    x + width / 2 > node.x && x - width / 2 < node.x + FLOW_CANVAS.nodeWidth
    && y + CANVAS_EDGE_LABEL.height / 2 > node.y && y - CANVAS_EDGE_LABEL.height / 2 < node.y + flowNodeHeight(node))
    || labels.some(label => Math.abs(x - label.x) < (width + label.width) / 2
      && Math.abs(y - label.y) < CANVAS_EDGE_LABEL.height + FLOW_CANVAS.labelGap)
  const orderedEdges = [...graph.edges].sort((left, right) => {
    const leftSource = nodes.get(left.from)
    const leftTarget = nodes.get(left.to)
    const rightSource = nodes.get(right.from)
    const rightTarget = nodes.get(right.to)
    const leftSpan = leftSource === undefined || leftTarget === undefined ? 0 : Math.abs(leftSource.x - leftTarget.x)
    const rightSpan = rightSource === undefined || rightTarget === undefined ? 0 : Math.abs(rightSource.x - rightTarget.x)
    return leftSpan - rightSpan
  })
  for (const edge of orderedEdges) {
    const source = nodes.get(edge.from)
    const target = nodes.get(edge.to)
    if (source === undefined || target === undefined) continue
    const portIndex = Math.max(0, source.outputs.findIndex(port => port.id === edge.port))
    const start = { x: source.x + FLOW_CANVAS.nodeWidth, y: source.y + flowNodeHeight(source) / 2
      + flowPortOffset(source, portIndex) }
    const end = { x: target.x, y: target.y + FLOW_CANVAS.nodeOutputTop }
    const reverse = end.x <= start.x + FLOW_CANVAS.routeChannel
    const distant = end.x - start.x > FLOW_CANVAS.nodeHorizontalGap + FLOW_CANVAS.routeChannel
    const width = edge.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding
    let points: FlowPoint[]
    let label: FlowPoint
    if (reverse || distant) {
      const startX = start.x + FLOW_CANVAS.routeMargin
      const endX = Math.max(0, end.x - FLOW_CANVAS.routeMargin)
      const spanLeft = Math.min(startX, endX)
      const spanRight = Math.max(startX, endX)
      const crossingNodes = graph.nodes.filter(node => node.x < spanRight
        && node.x + FLOW_CANVAS.nodeWidth > spanLeft)
      const spanNodes = crossingNodes.length > 0 ? crossingNodes : [source, target]
      const spanTop = Math.min(...spanNodes.map(node => node.y))
      const spanBottom = Math.max(...spanNodes.map(node => node.y + flowNodeHeight(node)))
      const corridorTop = target.y + flowNodeHeight(target)
      const corridorBottom = source.y
      const corridorY = (corridorTop + corridorBottom) / 2
      const corridorClear = edge.port === 'failed' && source.x === target.x
        && corridorBottom - corridorTop >= CANVAS_EDGE_LABEL.height
        && !overlaps((startX + endX) / 2, corridorY, width)
      const preferUpper = edge.port !== 'exhausted' && edge.port !== 'changes_needed' && edge.port !== 'passed'
      const upper = preferUpper && spanTop - FLOW_CANVAS.backLaneGap * (upperLanes + 1)
        >= FLOW_CANVAS.fitPadding + CANVAS_EDGE_LABEL.height / 2
      if (!corridorClear) {
        if (upper) upperLanes += 1
        else lowerLanes += 1
      }
      const laneY = corridorClear ? corridorY : upper
        ? spanTop - FLOW_CANVAS.backLaneGap * upperLanes
        : spanBottom + FLOW_CANVAS.backLaneGap * lowerLanes
      points = [start, { x: startX, y: start.y }, { x: startX, y: laneY },
        { x: endX, y: laneY }, { x: endX, y: end.y }, end]
      label = { x: (startX + endX) / 2, y: laneY }
    } else {
      const startX = start.x + FLOW_CANVAS.routeMargin
      const endX = end.x - FLOW_CANVAS.routeMargin
      const centerX = (startX + endX) / 2
      const laneY = start.y === end.y ? start.y : (start.y + end.y) / 2
      let labelY = laneY
      while (overlaps(centerX, labelY, width)) labelY -= CANVAS_EDGE_LABEL.height + FLOW_CANVAS.labelGap
      points = start.y === end.y ? [start, end]
        : [start, { x: startX, y: start.y }, { x: startX, y: laneY },
          { x: endX, y: laneY }, { x: endX, y: end.y }, end]
      label = { x: centerX, y: labelY }
    }
    labels.push({ ...label, width })
    routes.push({ id: edge.id, points, label, back: reverse })
  }
  const left = graph.nodes.length === 0 ? 0 : Math.min(...graph.nodes.map(node => node.x),
    ...routes.flatMap(route => route.points.map(point => point.x)), ...labels.map(label => label.x - label.width / 2))
  const topEdge = graph.nodes.length === 0 ? 0 : Math.min(...graph.nodes.map(node => node.y),
    ...routes.flatMap(route => route.points.map(point => point.y)), ...labels.map(label => label.y - CANVAS_EDGE_LABEL.height / 2))
  const right = Math.max(FLOW_CANVAS.nodeWidth, ...graph.nodes.map(node => node.x + FLOW_CANVAS.nodeWidth),
    ...routes.flatMap(route => route.points.map(point => point.x)), ...labels.map(label => label.x + label.width / 2))
  const bottomEdge = Math.max(FLOW_CANVAS.nodeHeight, ...graph.nodes.map(node => node.y + flowNodeHeight(node)),
    ...routes.flatMap(route => route.points.map(point => point.y)), ...labels.map(label => label.y + CANVAS_EDGE_LABEL.height / 2))
  return { routes, bounds: { left, top: topEdge, width: right - left, height: bottomEdge - topEdge },
    width: right + FLOW_CANVAS.fitPadding, height: bottomEdge + FLOW_CANVAS.fitPadding }
}
