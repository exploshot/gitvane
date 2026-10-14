import { describe, expect, it } from 'vitest'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import { FLOW_CANVAS } from '@/constants/flows'
import { flowNodeHeight, flowRoutePath, layoutFlow, routeFlow } from '@/composables/flowLayout'
import type { FlowPoint, FlowRoute } from '@/composables/flowLayout'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'
import { builtInFlowGraph } from '@/tests/support/flowGraphFixtures'

const edge = (from: string, port: string, to: string): NodeCanvasGraph['edges'][number] => ({
  id: `${from}:${port}`, from, port, to, label: port, taken: false,
})
const graph = builtInFlowGraph()

interface Segment { from: FlowPoint; to: FlowPoint; index: number; route: FlowRoute }
function segments(route: FlowRoute): Segment[] {
  return route.points.slice(1).flatMap((to, index) => {
    const from = route.points[index]!
    return from.x === to.x && from.y === to.y ? [] : [{ from, to, index, route }]
  })
}
function expectNoNodeIntersections(placed: NodeCanvasGraph, routes: readonly FlowRoute[]): number {
  expect(placed.nodes.length).toBeGreaterThan(0)
  expect(routes.length).toBeGreaterThan(0)
  let checks = 0
  for (const route of routes) {
    const routeSegments = segments(route)
    expect(routeSegments.length).toBeGreaterThan(0)
    for (const segment of routeSegments) {
      for (const node of placed.nodes) {
        const crosses = Math.max(segment.from.x, segment.to.x) > node.x
          && Math.min(segment.from.x, segment.to.x) < node.x + FLOW_CANVAS.nodeWidth
          && Math.max(segment.from.y, segment.to.y) > node.y
          && Math.min(segment.from.y, segment.to.y) < node.y + flowNodeHeight(node)
        expect(crosses, `${route.id} crosses ${node.id}`).toBe(false)
        checks += 1
      }
    }
  }
  expect(checks).toBeGreaterThan(0)
  return checks
}
function placedGraph(layout: ReturnType<typeof layoutFlow>): NodeCanvasGraph {
  return { nodes: graph.nodes.map(item => ({ ...item, ...layout.positions.get(item.id)! })), edges: graph.edges }
}
function expectRouteGeometry(placed: NodeCanvasGraph, layout: ReturnType<typeof routeFlow>): void {
  expect(placed.nodes.length).toBeGreaterThan(0)
  expect(placed.edges.length).toBeGreaterThan(0)
  expect(layout.routes.length).toBe(placed.edges.length)
  let clearanceChecks = 0
  let labelChecks = 0
  let boundsChecks = 0
  for (const route of layout.routes) {
    const routedEdge = placed.edges.find(item => item.id === route.id)!
    const routeSegments = segments(route)
    expect(routeSegments.length).toBeGreaterThan(0)
    for (const point of route.points) {
      expect(point.x).toBeGreaterThanOrEqual(0)
      expect(point.x).toBeLessThanOrEqual(layout.width)
      expect(point.y).toBeGreaterThanOrEqual(0)
      expect(point.y).toBeLessThanOrEqual(layout.height)
      boundsChecks += 1
    }
    const label = route.label
    if (routedEdge.label.length > 0) {
      expect(label).toBeDefined()
      expect(label!.width).toBe(routedEdge.label.length * CANVAS_EDGE_LABEL.characterWidth
        + CANVAS_EDGE_LABEL.padding)
      expect(label!.height).toBe(CANVAS_EDGE_LABEL.height)
      expect(label!.x - label!.width / 2).toBeGreaterThanOrEqual(0)
      expect(label!.x + label!.width / 2).toBeLessThanOrEqual(layout.width)
      expect(label!.y - label!.height / 2).toBeGreaterThanOrEqual(0)
      expect(label!.y + label!.height / 2).toBeLessThanOrEqual(layout.height)
    }
    for (const item of placed.nodes) {
      const bottom = item.y + flowNodeHeight(item)
      if (label !== undefined) {
        const crosses = label.x + label.width / 2 > item.x && label.x - label.width / 2 < item.x + FLOW_CANVAS.nodeWidth
          && label.y + label.height / 2 > item.y && label.y - label.height / 2 < bottom
        expect(crosses, `${route.id} label crosses ${item.id}`).toBe(false)
        labelChecks += 1
      }
      for (const segment of routeSegments) {
        if ((item.id === routedEdge.from && segment.index === 0)
          || (item.id === routedEdge.to && segment.index === route.points.length - 2)) continue
        const near = Math.max(segment.from.x, segment.to.x) > item.x - FLOW_CANVAS.routeClearance
          && Math.min(segment.from.x, segment.to.x) < item.x + FLOW_CANVAS.nodeWidth + FLOW_CANVAS.routeClearance
          && Math.max(segment.from.y, segment.to.y) > item.y - FLOW_CANVAS.routeClearance
          && Math.min(segment.from.y, segment.to.y) < bottom + FLOW_CANVAS.routeClearance
        expect(near, `${route.id} approaches ${item.id}`).toBe(false)
        clearanceChecks += 1
      }
    }
  }
  expect(boundsChecks).toBeGreaterThan(0)
  expect(clearanceChecks).toBeGreaterThan(0)
  expect(labelChecks).toBeGreaterThan(0)
}
function expectSeparatedChannels(layout: ReturnType<typeof routeFlow>): void {
  const channels = layout.routes.flatMap(route => segments(route).filter(segment =>
    segment.index > 0 && segment.index < route.points.length - 3))
  expect(channels.length).toBeGreaterThan(1)
  let pairs = 0
  for (let left = 0; left < channels.length; left += 1) {
    const a = channels[left]!
    for (let right = left + 1; right < channels.length; right += 1) {
      const b = channels[right]!
      if (a.route.id === b.route.id) continue
      const vertical = a.from.x === a.to.x && b.from.x === b.to.x
      const horizontal = a.from.y === a.to.y && b.from.y === b.to.y
      if (!vertical && !horizontal) continue
      const overlap = vertical
        ? Math.min(Math.max(a.from.y, a.to.y), Math.max(b.from.y, b.to.y))
          - Math.max(Math.min(a.from.y, a.to.y), Math.min(b.from.y, b.to.y))
        : Math.min(Math.max(a.from.x, a.to.x), Math.max(b.from.x, b.to.x))
          - Math.max(Math.min(a.from.x, a.to.x), Math.min(b.from.x, b.to.x))
      if (overlap <= 0) continue
      const distance = vertical ? Math.abs(a.from.x - b.from.x) : Math.abs(a.from.y - b.from.y)
      expect(distance, `${a.route.id} and ${b.route.id} share a channel`)
        .toBeGreaterThanOrEqual(FLOW_CANVAS.routeChannelSpacing)
      pairs += 1
    }
  }
  expect(pairs).toBeGreaterThan(0)
}

describe('flow layout', () => {
  it('keeps every built-in designer edge outside node boxes and every label separate', () => {
    expect(graph.nodes.length).toBe(9)
    expect(graph.edges.length).toBe(11)
    const layout = routeFlow(graph)
    expect(layout.routes.length).toBe(graph.edges.length)
    const labels = layout.routes.flatMap(route => route.label === undefined ? [] : [route.label])
    expect(labels.length).toBe(graph.edges.length)
    const segmentChecks = expectNoNodeIntersections(graph, layout.routes)
    let nodeLabelChecks = 0
    let labelPairChecks = 0
    for (const label of labels) {
      for (const item of graph.nodes) {
        const crosses = label.x + label.width / 2 > item.x
          && label.x - label.width / 2 < item.x + FLOW_CANVAS.nodeWidth
          && label.y + label.height / 2 > item.y
          && label.y - label.height / 2 < item.y + flowNodeHeight(item)
        expect(crosses).toBe(false)
        nodeLabelChecks += 1
      }
    }
    for (let left = 0; left < labels.length; left += 1) {
      for (let right = left + 1; right < labels.length; right += 1) {
        const a = labels[left]!
        const b = labels[right]!
        const overlaps = a.x + a.width / 2 > b.x - b.width / 2
          && a.x - a.width / 2 < b.x + b.width / 2
          && a.y + a.height / 2 > b.y - b.height / 2
          && a.y - a.height / 2 < b.y + b.height / 2
        expect(overlaps).toBe(false)
        labelPairChecks += 1
      }
    }
    expect(segmentChecks).toBeGreaterThan(graph.nodes.length * graph.edges.length)
    expect(nodeLabelChecks).toBe(graph.nodes.length * labels.length)
    expect(labelPairChecks).toBe(labels.length * (labels.length - 1) / 2)
  })

  it('routes the default delivery flow with clear channels, bounded points, and edge labels', () => {
    expect(graph.nodes.length).toBe(9)
    expect(graph.edges.length).toBe(11)
    const layout = layoutFlow(graph)
    expect(layout.positions.size).toBe(graph.nodes.length)
    const cleanupPosition = layout.positions.get('cleanup')!
    const gatePosition = layout.positions.get('integrate')!
    expect(cleanupPosition.x).toBeGreaterThan(gatePosition.x)
    expect(cleanupPosition.y).toBeGreaterThan(gatePosition.y)
    const placed = placedGraph(layout)
    expectRouteGeometry(placed, layout)
    expectSeparatedChannels(layout)
    const labelled = layout.routes.filter(route => route.label !== undefined)
    expect(labelled.length).toBeGreaterThan(0)
    expect(labelled.length).toBe(graph.edges.length)
    const back = layout.routes.filter(route => route.back)
    expect(back.length).toBeGreaterThan(0)
    expect(back.length).toBe(2)
    expect(new Set(back.map(route => route.points[3]!.y)).size).toBe(back.length)
    for (const route of back) {
      const spanLeft = Math.min(route.points[3]!.x, route.points[4]!.x)
      const spanRight = Math.max(route.points[3]!.x, route.points[4]!.x)
      const crossed = placed.nodes.filter(item => item.x < spanRight
        && item.x + FLOW_CANVAS.nodeWidth > spanLeft)
      expect(crossed.length).toBeGreaterThan(0)
      expect(route.points[3]!.y).toBeLessThan(Math.min(...crossed.map(item => item.y)))
      expect(flowRoutePath(route.points).match(/ Q /g)?.length).toBeGreaterThan(0)
    }
    const cleanup = layout.routes.find(route => route.id === 'integrate:passed')!
    const directions = segments(cleanup).map(item => item.from.x === item.to.x ? 'vertical' : 'horizontal')
    expect(directions.length).toBeGreaterThan(0)
    const bends = directions.slice(1).filter((direction, index) => direction !== directions[index])
    expect(bends.length).toBeLessThanOrEqual(2)
  })

  it('keeps a back-edge outside its source when the next card leaves less than route clearance', () => {
    const sourceX = 496
    const blockerX = 672
    const source = graph.nodes.find(node => node.id === 'repair')!
    const target = graph.nodes.find(node => node.id === 'package')!
    const blocker = graph.nodes.find(node => node.id === 'review')!
    const placed: NodeCanvasGraph = {
      nodes: [{ ...source, x: sourceX, y: FLOW_CANVAS.mainRowY },
        { ...target, x: FLOW_CANVAS.fitPadding, y: FLOW_CANVAS.mainRowY },
        { ...blocker, x: blockerX, y: FLOW_CANVAS.mainRowY }],
      edges: [edge('repair', 'retry', 'package')],
    }
    expect(placed.nodes.length).toBeGreaterThan(0)
    expect(placed.edges.length).toBeGreaterThan(0)
    const layout = routeFlow(placed)
    expect(layout.routes).toHaveLength(placed.edges.length)
    const route = layout.routes[0]!
    expect(route.back).toBe(true)
    expect(route.points[2]!.x).toBeGreaterThan(sourceX + FLOW_CANVAS.nodeWidth)
    expect(route.points[2]!.x).toBeLessThan(blockerX)
    const intersectionsChecked = expectNoNodeIntersections(placed, layout.routes)
    expect(intersectionsChecked).toBe(segments(route).length * placed.nodes.length)
  })

  it('keeps three overlapping back edges in separate span-local lanes', () => {
    const ids = ['package', 'plan', 'implement', 'review']
    expect(ids.length).toBe(4)
    const placed: NodeCanvasGraph = {
      nodes: ids.map((id, index) => ({ ...graph.nodes.find(item => item.id === id)!,
        outputs: (id === 'package' ? [] : id === 'plan' ? ['completed']
          : id === 'implement' ? ['failed'] : ['retry']).map(outcome => ({ id: outcome, label: outcome })),
        x: FLOW_CANVAS.fitPadding + FLOW_CANVAS.nodeWidth
          + index * (FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap),
        y: FLOW_CANVAS.mainRowY })),
      edges: [edge('plan', 'completed', 'package'), edge('implement', 'failed', 'package'),
        edge('review', 'retry', 'package')],
    }
    expect(placed.edges.length).toBe(3)
    const layout = routeFlow(placed)
    expectRouteGeometry(placed, layout)
    expectSeparatedChannels(layout)
    const lanes = layout.routes.map(route => route.points[3]!.y)
    expect(lanes.length).toBe(3)
    expect(new Set(lanes).size).toBe(lanes.length)
    for (let index = 1; index < lanes.length; index += 1) {
      expect(Math.abs(lanes[index]! - lanes[index - 1]!)).toBeGreaterThanOrEqual(FLOW_CANVAS.backLaneGap)
    }
    expect(lanes.every(y => y < FLOW_CANVAS.mainRowY)).toBe(true)
  })
})
