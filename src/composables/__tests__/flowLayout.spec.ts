import { describe, expect, it } from 'vitest'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import { FLOW_CANVAS } from '@/constants/flows'
import { flowNodeHeight, flowRoutePath, layoutFlow, routeFlow } from '@/composables/flowLayout'
import type { FlowPoint, FlowRoute } from '@/composables/flowLayout'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

const TYPES: Record<string, string> = { package: 'package.received', plan: 'agents.plan', implement: 'agents.run',
  review: 'agents.review', repair: 'control.retry', attention: 'control.attention', harvest: 'delivery.harvest',
  integrate: 'delivery.integrate', cleanup: 'delivery.cleanup' }
const node = (id: string, outcomes: string[]): NodeCanvasGraph['nodes'][number] => ({
  id, label: id, subtitle: TYPES[id]!, icon: '', x: 0, y: 0, state: 'idle', input: true,
  outputs: outcomes.map(outcome => ({ id: outcome, label: outcome })), problems: [],
})
const edge = (from: string, port: string, to: string): NodeCanvasGraph['edges'][number] => ({
  id: `${from}:${port}`, from, port, to, label: port, taken: false,
})
const graph: NodeCanvasGraph = {
  nodes: [node('package', ['received']), node('plan', ['completed']), node('implement', ['completed', 'failed']),
    node('review', ['accepted', 'changes_needed']), node('repair', ['retry', 'exhausted']),
    node('attention', []), node('harvest', ['completed']), node('integrate', ['passed', 'failed']), node('cleanup', [])],
  edges: [edge('package', 'received', 'plan'), edge('plan', 'completed', 'implement'),
    edge('implement', 'completed', 'review'), edge('implement', 'failed', 'repair'),
    edge('review', 'accepted', 'harvest'), edge('review', 'changes_needed', 'repair'),
    edge('repair', 'retry', 'implement'), edge('repair', 'exhausted', 'attention'),
    edge('harvest', 'completed', 'integrate'), edge('integrate', 'passed', 'cleanup'),
    edge('integrate', 'failed', 'repair')],
}

interface Segment { from: FlowPoint; to: FlowPoint; index: number; route: FlowRoute }
function segments(route: FlowRoute): Segment[] {
  return route.points.slice(1).flatMap((to, index) => {
    const from = route.points[index]!
    return from.x === to.x && from.y === to.y ? [] : [{ from, to, index, route }]
  })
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
      const longest = [...routeSegments].sort((left, right) =>
        Math.abs(right.to.x - right.from.x) + Math.abs(right.to.y - right.from.y)
        - Math.abs(left.to.x - left.from.x) - Math.abs(left.to.y - left.from.y))[0]!
      expect(label!.x).toBe((longest.from.x + longest.to.x) / 2)
      expect(label!.y).toBe((longest.from.y + longest.to.y) / 2)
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

  it('keeps three overlapping back edges in separate span-local lanes', () => {
    const ids = ['package', 'plan', 'implement', 'review']
    expect(ids.length).toBe(4)
    const placed: NodeCanvasGraph = {
      nodes: ids.map((id, index) => ({ ...node(id, id === 'package' ? []
        : id === 'plan' ? ['completed'] : id === 'implement' ? ['failed'] : ['retry']),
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
