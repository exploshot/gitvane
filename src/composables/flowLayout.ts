import { FLOW_CANVAS, FLOW_COPY } from '@/constants/flows'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import type { NodeCanvasGraph, NodeCanvasNode } from '@/types/nodeCanvas'

export interface FlowPoint { x: number; y: number }
export interface FlowLabel extends FlowPoint { width: number; height: number }
export interface FlowRoute { id: string; points: FlowPoint[]; label?: FlowLabel; back: boolean }
export interface FlowLayout { positions: Map<string, FlowPoint>; routes: FlowRoute[]; bounds: { left: number; top: number; width: number; height: number }; width: number; height: number }

export function flowRoutePath(points: readonly { x: number; y: number }[] | undefined): string {
  if (points === undefined || points.length === 0) return ''
  const distinct = points.filter((point, index) => index === 0
    || point.x !== points[index - 1]!.x || point.y !== points[index - 1]!.y)
  const path = [`M ${distinct[0]!.x} ${distinct[0]!.y}`]
  for (let index = 1; index < distinct.length - 1; index += 1) {
    const previous = distinct[index - 1]!
    const corner = distinct[index]!
    const next = distinct[index + 1]!
    const approachLength = Math.hypot(corner.x - previous.x, corner.y - previous.y)
    const departureLength = Math.hypot(next.x - corner.x, next.y - corner.y)
    if (approachLength === 0 || departureLength === 0) continue
    if ((index === distinct.length - 2 && departureLength <= FLOW_CANVAS.routeStubLength)
      || (corner.x - previous.x) * (next.y - corner.y)
      === (corner.y - previous.y) * (next.x - corner.x)) {
      path.push(`L ${corner.x} ${corner.y}`)
      continue
    }
    const radius = Math.min(FLOW_CANVAS.edgeCornerRadius, approachLength / 2, departureLength / 2)
    const approach = { x: corner.x - (corner.x - previous.x) * radius / approachLength,
      y: corner.y - (corner.y - previous.y) * radius / approachLength }
    const departure = { x: corner.x + (next.x - corner.x) * radius / departureLength,
      y: corner.y + (next.y - corner.y) * radius / departureLength }
    path.push(`L ${approach.x} ${approach.y} Q ${corner.x} ${corner.y} ${departure.x} ${departure.y}`)
  }
  const last = distinct[distinct.length - 1]!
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
  return Math.max(FLOW_CANVAS.nodeHeight + (node.run?.checkpoint ? FLOW_CANVAS.nodeCheckpointHeight : 0),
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
  const columnChannels = Math.max(1, ...graph.nodes.map(node =>
    graph.edges.filter(edge => edge.from === node.id).length))
  const labelWidth = Math.max(0, ...graph.edges.map(edge =>
    edge.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding))
  const columnGap = Math.max(FLOW_CANVAS.nodeHorizontalGap,
    columnChannels * FLOW_CANVAS.routeChannelSpacing + 2 * FLOW_CANVAS.routeClearance,
    labelWidth + 2 * (FLOW_CANVAS.routeClearance + FLOW_CANVAS.edgeCornerRadius))
  const rowChannels = Math.max(1, ...graph.nodes.filter(node => !columns.has(node.id)).map(node => {
    const feeder = graph.edges.find(edge => edge.to === node.id && columns.has(edge.from))
      ?? graph.edges.find(edge => edge.to === node.id)
    return feeder === undefined ? 1 : graph.edges.filter(edge =>
      (edge.from === feeder.from && edge.to === node.id)
      || (edge.from === node.id && edge.to === feeder.from)).length
  }))
  const rowGap = Math.max(FLOW_CANVAS.nodeVerticalGap,
    rowChannels * FLOW_CANVAS.routeChannelSpacing + 2 * FLOW_CANVAS.routeClearance)
  const step = FLOW_CANVAS.nodeWidth + columnGap
  for (const [id, column] of columns) positions.set(id, {
    x: FLOW_CANVAS.fitPadding + column * step, y: FLOW_CANVAS.mainRowY,
  })
  const branches = graph.nodes.filter(node => !positions.has(node.id))
  while (branches.length > 0) {
    const ready = branches.findIndex(node => graph.edges.some(edge =>
      edge.to === node.id && positions.has(edge.from)))
    const node = branches.splice(Math.max(0, ready), 1)[0]!
    const incoming = graph.edges.find(edge => edge.to === node.id && positions.has(edge.from))
    const sourcePosition = incoming === undefined ? undefined : positions.get(incoming.from)
    const sourceNode = incoming === undefined ? undefined : graph.nodes.find(item => item.id === incoming.from)
    const x = (node.subtitle === 'control.attention' || node.subtitle === 'delivery.cleanup')
      && sourcePosition !== undefined
      ? sourcePosition.x + step : sourcePosition?.x ?? FLOW_CANVAS.fitPadding
    let y = node.subtitle === 'delivery.cleanup' && sourcePosition !== undefined && sourceNode !== undefined
      ? sourcePosition.y + flowNodeHeight(sourceNode) + rowGap
      : node.subtitle === 'control.attention' && sourceNode?.subtitle === 'control.retry' && sourcePosition !== undefined
        ? sourcePosition.y : FLOW_CANVAS.mainRowY - flowNodeHeight(node) - rowGap
    while (graph.nodes.some(other => {
      const point = positions.get(other.id)
      return point !== undefined && point.x === x
        && y < point.y + flowNodeHeight(other) && y + flowNodeHeight(node) > point.y
    })) {
      y += flowNodeHeight(node) + rowGap
    }
    positions.set(node.id, { x, y })
  }
  const upperRoutes = graph.edges.filter(edge => {
    const source = positions.get(edge.from)
    const target = positions.get(edge.to)
    return source !== undefined && target !== undefined
      && (target.x < source.x || graph.nodes.some(node => {
        const point = positions.get(node.id)
        return point !== undefined && point.x > source.x && point.x < target.x
      }))
  }).length
  const top = Math.min(...[...positions.values()].map(point => point.y))
  const requiredTop = FLOW_CANVAS.fitPadding + FLOW_CANVAS.routeClearance
    + CANVAS_EDGE_LABEL.height / 2 + FLOW_CANVAS.labelGap
    + upperRoutes * FLOW_CANVAS.backLaneGap
  if (top < requiredTop) {
    for (const point of positions.values()) point.y += requiredTop - top
  }
  const laidOut = { nodes: graph.nodes.map(node => ({ ...node, ...positions.get(node.id) })), edges: graph.edges }
  return { positions, ...routeFlow(laidOut) }
}

export function routeFlow(graph: NodeCanvasGraph): Omit<FlowLayout, 'positions'> {
  const nodes = new Map(graph.nodes.map(node => [node.id, node]))
  const routedEdges = graph.edges.filter(edge => nodes.has(edge.from) && nodes.has(edge.to))
  const sourceChannels = new Map<string, number>()
  const targetChannels = new Map<string, number>()
  for (const column of new Set(graph.nodes.map(node => node.x))) {
    const leaving = routedEdges.filter(edge => nodes.get(edge.from)!.x === column)
      .sort((left, right) => nodes.get(left.from)!.y - nodes.get(right.from)!.y
        || nodes.get(left.from)!.outputs.findIndex(port => port.id === left.port)
          - nodes.get(right.from)!.outputs.findIndex(port => port.id === right.port)
        || left.id.localeCompare(right.id))
    leaving.forEach((edge, index) => sourceChannels.set(edge.id, index))
    const entering = routedEdges.filter(edge => nodes.get(edge.to)!.x === column)
      .sort((left, right) => nodes.get(left.to)!.y - nodes.get(right.to)!.y
        || nodes.get(left.from)!.x - nodes.get(right.from)!.x
        || left.id.localeCompare(right.id))
    entering.forEach((edge, index) => targetChannels.set(edge.id, index))
  }
  const routes: FlowRoute[] = []
  const placedLabels: FlowLabel[] = []
  const labelFits = (label: FlowLabel): boolean => {
    const left = label.x - label.width / 2
    const right = label.x + label.width / 2
    const top = label.y - label.height / 2
    const bottom = label.y + label.height / 2
    return graph.nodes.every(node => right <= node.x - FLOW_CANVAS.labelGap
      || left >= node.x + FLOW_CANVAS.nodeWidth + FLOW_CANVAS.labelGap
      || bottom <= node.y - FLOW_CANVAS.labelGap
      || top >= node.y + flowNodeHeight(node) + FLOW_CANVAS.labelGap)
      && placedLabels.every(other => right <= other.x - other.width / 2 - FLOW_CANVAS.labelGap
        || left >= other.x + other.width / 2 + FLOW_CANVAS.labelGap
        || bottom <= other.y - other.height / 2 - FLOW_CANVAS.labelGap
        || top >= other.y + other.height / 2 + FLOW_CANVAS.labelGap)
  }
  const clearChannel = (y: number, left: number, right: number): boolean => graph.nodes.every(node =>
    y <= node.y - FLOW_CANVAS.routeClearance
    || y >= node.y + flowNodeHeight(node) + FLOW_CANVAS.routeClearance
    || right <= node.x - FLOW_CANVAS.routeClearance
    || left >= node.x + FLOW_CANVAS.nodeWidth + FLOW_CANVAS.routeClearance)
  const clearVertical = (x: number, top: number, bottom: number): boolean => graph.nodes.every(node =>
    x <= node.x - FLOW_CANVAS.routeClearance
    || x >= node.x + FLOW_CANVAS.nodeWidth + FLOW_CANVAS.routeClearance
    || bottom <= node.y - FLOW_CANVAS.routeClearance
    || top >= node.y + flowNodeHeight(node) + FLOW_CANVAS.routeClearance)
  const backEdges = routedEdges.filter(edge => nodes.get(edge.to)!.x < nodes.get(edge.from)!.x)
    .sort((left, right) => {
      const leftSpan = nodes.get(left.from)!.x - nodes.get(left.to)!.x
      const rightSpan = nodes.get(right.from)!.x - nodes.get(right.to)!.x
      return leftSpan - rightSpan || left.id.localeCompare(right.id)
    })
  const backLanes = new Map<string, number>()
  for (const edge of backEdges) {
    const source = nodes.get(edge.from)!
    const target = nodes.get(edge.to)!
    const left = target.x - FLOW_CANVAS.routeClearance - FLOW_CANVAS.edgeCornerRadius
      - targetChannels.get(edge.id)! * FLOW_CANVAS.routeChannelSpacing
    const right = source.x + FLOW_CANVAS.nodeWidth + FLOW_CANVAS.routeClearance
      + FLOW_CANVAS.edgeCornerRadius + sourceChannels.get(edge.id)! * FLOW_CANVAS.routeChannelSpacing
    const crossed = graph.nodes.filter(node => node.x < right && node.x + FLOW_CANVAS.nodeWidth > left)
    const spanTop = Math.min(...crossed.map(node => node.y))
    let lane = spanTop - FLOW_CANVAS.routeClearance - CANVAS_EDGE_LABEL.height / 2 - FLOW_CANVAS.labelGap
    while ([...backLanes.values()].some(other => Math.abs(other - lane) < FLOW_CANVAS.backLaneGap)) {
      lane -= FLOW_CANVAS.backLaneGap
    }
    if (lane < CANVAS_EDGE_LABEL.height / 2) {
      lane = Math.max(...graph.nodes.map(node => node.y + flowNodeHeight(node)))
        + FLOW_CANVAS.routeClearance + CANVAS_EDGE_LABEL.height / 2 + FLOW_CANVAS.labelGap
      while ([...backLanes.values()].some(other => Math.abs(other - lane) < FLOW_CANVAS.backLaneGap)) {
        lane += FLOW_CANVAS.backLaneGap
      }
    }
    backLanes.set(edge.id, lane)
  }
  const corridors: { y: number; left: number; right: number }[] = []
  const occupiedChannel = (y: number, left: number, right: number): boolean => corridors.some(corridor =>
    Math.abs(corridor.y - y) < CANVAS_EDGE_LABEL.height + FLOW_CANVAS.labelGap
    && corridor.left < right && corridor.right > left)
  for (const edge of routedEdges) {
    const source = nodes.get(edge.from)
    const target = nodes.get(edge.to)
    if (source === undefined || target === undefined) continue
    const portIndex = source.outputs.findIndex(port => port.id === edge.port)
    const start = { x: source.x + FLOW_CANVAS.nodeWidth, y: source.y + flowNodeHeight(source) / 2
      + flowPortOffset(source, Math.max(0, portIndex)) }
    const end = { x: target.x, y: target.y + FLOW_CANVAS.nodeOutputTop }
    const reverse = target.x < source.x
    const sameColumn = target.x === source.x
    const distant = graph.nodes.some(node => node.x > source.x && node.x < target.x)
    const startX = start.x + FLOW_CANVAS.routeClearance + FLOW_CANVAS.edgeCornerRadius
      + sourceChannels.get(edge.id)! * FLOW_CANVAS.routeChannelSpacing
    const endX = end.x - FLOW_CANVAS.routeClearance - FLOW_CANVAS.edgeCornerRadius
      - targetChannels.get(edge.id)! * FLOW_CANVAS.routeChannelSpacing
    const exit = { x: start.x + FLOW_CANVAS.routeStubLength, y: start.y }
    const entry = { x: end.x - FLOW_CANVAS.routeStubLength, y: end.y }
    let points: FlowPoint[]
    if (reverse) {
      const laneY = backLanes.get(edge.id)!
      const blockerX = Math.min(...graph.nodes.filter(node => node.id !== source.id
        && node.x > start.x && node.y < start.y && node.y + flowNodeHeight(node) > start.y)
        .map(node => node.x))
      const departureLimit = Math.min(startX, blockerX - FLOW_CANVAS.routeClearance)
      const arrivalLimit = Math.max(endX, ...graph.nodes.filter(node => node.id !== target.id
        && node.x + FLOW_CANVAS.nodeWidth < end.x
        && node.y < end.y && node.y + flowNodeHeight(node) > end.y)
        .map(node => node.x + FLOW_CANVAS.nodeWidth + FLOW_CANVAS.routeClearance))
      let departureX = departureLimit > start.x ? departureLimit : start.x + (blockerX - start.x) / 2
      while (departureX > exit.x && !clearVertical(departureX, Math.min(start.y, laneY), Math.max(start.y, laneY))) {
        departureX -= FLOW_CANVAS.routeChannelSpacing
      }
      const reverseExit = { x: Math.min(exit.x, departureX), y: start.y }
      let arrivalX = arrivalLimit
      while (arrivalX < entry.x && !clearVertical(arrivalX, Math.min(end.y, laneY), Math.max(end.y, laneY))) {
        arrivalX += FLOW_CANVAS.routeChannelSpacing
      }
      points = [start, reverseExit, { x: departureX, y: start.y }, { x: departureX, y: laneY },
        { x: arrivalX, y: laneY }, { x: arrivalX, y: end.y }, entry, end]
    } else if (sameColumn) {
      let channelY = Math.min(source.y + flowNodeHeight(source), target.y + flowNodeHeight(target))
        + FLOW_CANVAS.routeClearance + CANVAS_EDGE_LABEL.height / 2
      while (!clearChannel(channelY, endX, startX)
        || occupiedChannel(channelY, endX, startX)) {
        channelY += CANVAS_EDGE_LABEL.height + FLOW_CANVAS.labelGap
      }
      corridors.push({ y: channelY, left: endX, right: startX })
      points = [start, exit, { x: startX, y: start.y }, { x: startX, y: channelY },
        { x: endX, y: channelY }, { x: endX, y: end.y }, entry, end]
    } else if (distant) {
      const crossed = graph.nodes.filter(node => node.x < endX && node.x + FLOW_CANVAS.nodeWidth > startX)
      let channelY = Math.min(...crossed.map(node => node.y))
        - FLOW_CANVAS.routeClearance - CANVAS_EDGE_LABEL.height / 2 - FLOW_CANVAS.labelGap
      while ([...backLanes.values()].some(lane => Math.abs(lane - channelY) < FLOW_CANVAS.backLaneGap)) {
        channelY -= FLOW_CANVAS.backLaneGap
      }
      if (channelY < FLOW_CANVAS.fitPadding) {
        channelY = Math.max(...graph.nodes.map(node => node.y + flowNodeHeight(node)))
          + FLOW_CANVAS.routeClearance + CANVAS_EDGE_LABEL.height / 2 + FLOW_CANVAS.labelGap
      }
      while (occupiedChannel(channelY, startX, endX)) channelY += CANVAS_EDGE_LABEL.height + FLOW_CANVAS.labelGap
      corridors.push({ y: channelY, left: startX, right: endX })
      points = [start, exit, { x: startX, y: start.y }, { x: startX, y: channelY },
        { x: endX, y: channelY }, { x: endX, y: end.y }, entry, end]
    } else {
      const channelX = end.x - FLOW_CANVAS.routeClearance
        - targetChannels.get(edge.id)! * FLOW_CANVAS.routeChannelSpacing
      const width = edge.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding
      if (width + 2 * FLOW_CANVAS.labelGap > end.x - start.x) {
        let channelY = Math.max(source.y + flowNodeHeight(source), target.y + flowNodeHeight(target))
          + FLOW_CANVAS.routeClearance + CANVAS_EDGE_LABEL.height / 2 + FLOW_CANVAS.labelGap
        while (!clearChannel(channelY, startX, endX)
          || occupiedChannel(channelY, startX, endX)) channelY += CANVAS_EDGE_LABEL.height + FLOW_CANVAS.labelGap
        corridors.push({ y: channelY, left: startX, right: endX })
        points = [start, exit, { x: startX, y: start.y }, { x: startX, y: channelY },
          { x: endX, y: channelY }, { x: endX, y: end.y }, entry, end]
      } else {
        points = [start, { x: channelX, y: start.y }, { x: channelX, y: end.y }, entry, end]
      }
    }
    let label: FlowLabel | undefined
    if (edge.label.length > 0) {
      const width = edge.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding
      const segments = points.slice(1).map((point, index) => ({
        from: points[index]!, to: point,
        length: Math.abs(point.x - points[index]!.x) + Math.abs(point.y - points[index]!.y),
      })).sort((left, right) => right.length - left.length)
      for (const segment of segments) {
        const horizontal = segment.from.y === segment.to.y
        const minimum = horizontal ? width : CANVAS_EDGE_LABEL.height
        if (segment.length === 0) continue
        for (let offset = 0; offset <= Math.max(0, (segment.length - minimum) / 2); offset += FLOW_CANVAS.labelGap) {
          const middle = (segment.length / 2)
          for (const distance of offset === 0 ? [middle] : [middle - offset, middle + offset]) {
            const direction = horizontal ? Math.sign(segment.to.x - segment.from.x)
              : Math.sign(segment.to.y - segment.from.y)
            const candidate = { x: horizontal ? segment.from.x + direction * distance : segment.from.x,
              y: horizontal ? segment.from.y : segment.from.y + direction * distance,
              width, height: CANVAS_EDGE_LABEL.height }
            if (labelFits(candidate)) { label = candidate; break }
          }
          if (label !== undefined) break
        }
        if (label !== undefined) break
      }
      if (label === undefined) {
        const x = (start.x + end.x) / 2
        let y = Math.max(...graph.nodes.map(node => node.y + flowNodeHeight(node)))
          + FLOW_CANVAS.routeClearance + CANVAS_EDGE_LABEL.height / 2
        while (!labelFits({ x, y, width, height: CANVAS_EDGE_LABEL.height })) y += CANVAS_EDGE_LABEL.height + FLOW_CANVAS.labelGap
        label = { x, y, width, height: CANVAS_EDGE_LABEL.height }
      }
      placedLabels.push(label)
    }
    routes.push({ id: edge.id, points, label, back: reverse })
  }
  const labels = routes.flatMap(route => route.label === undefined ? [] : [route.label])
  const left = graph.nodes.length === 0 ? 0 : Math.min(...graph.nodes.map(node => node.x),
    ...routes.flatMap(route => route.points.map(point => point.x)), ...labels.map(label => label.x - label.width / 2))
  const topEdge = graph.nodes.length === 0 ? 0 : Math.min(...graph.nodes.map(node => node.y),
    ...routes.flatMap(route => route.points.map(point => point.y)), ...labels.map(label => label.y - label.height / 2))
  const right = Math.max(FLOW_CANVAS.nodeWidth, ...graph.nodes.map(node => node.x + FLOW_CANVAS.nodeWidth),
    ...routes.flatMap(route => route.points.map(point => point.x)), ...labels.map(label => label.x + label.width / 2))
  const bottomEdge = Math.max(FLOW_CANVAS.nodeHeight, ...graph.nodes.map(node => node.y + flowNodeHeight(node)),
    ...routes.flatMap(route => route.points.map(point => point.y)), ...labels.map(label => label.y + label.height / 2))
  return { routes, bounds: { left, top: topEdge, width: right - left, height: bottomEdge - topEdge },
    width: right + FLOW_CANVAS.fitPadding, height: bottomEdge + FLOW_CANVAS.fitPadding }
}
