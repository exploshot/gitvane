import { describe, expect, it } from 'vitest'
import { FLOW_CANVAS, FLOW_COPY } from '@/constants/flows'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import { calculateCanvasFit } from '@/composables/useCanvasViewport'
import { flowNodeHeight, flowRoutePath, layoutFlow, routeFlow } from '@/composables/flowLayout'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

const TYPES: Record<string, string> = { package: 'package.received', plan: 'agents.plan', implement: 'agents.run',
  review: 'agents.review', repair: 'control.retry', attention: 'control.attention', harvest: 'delivery.harvest',
  integrate: 'delivery.integrate', cleanup: 'delivery.cleanup' }
const MIN_VERTICAL_FILL = 0.75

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

function expectGeometry(graph: NodeCanvasGraph, layout: ReturnType<typeof routeFlow>): void {
  expect(layout.routes.length).toBeGreaterThan(0)
  const labels = layout.routes.map(route => route.label)
  expect(labels.length).toBeGreaterThan(0)
  for (const route of layout.routes) {
    expect(route.points.length).toBeGreaterThan(1)
    const edge = graph.edges.find(item => item.id === route.id)!
    const width = edge.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding
    const label = route.label
    expect(label.width).toBe(width)
    expect(label.height).toBe(CANVAS_EDGE_LABEL.height)
    expect(label.x - width / 2).toBeGreaterThanOrEqual(layout.bounds.left)
    expect(label.x + width / 2).toBeLessThanOrEqual(layout.bounds.left + layout.bounds.width)
    expect(label.y - label.height / 2).toBeGreaterThanOrEqual(layout.bounds.top)
    expect(label.y + label.height / 2).toBeLessThanOrEqual(layout.bounds.top + layout.bounds.height)
    expect(label.x).toBe((route.points[2]!.x + route.points[3]!.x) / 2)
    expect(label.y).toBe(route.points[2]!.y)
    for (const point of route.points) {
      expect(point.x).toBeGreaterThanOrEqual(layout.bounds.left)
      expect(point.x).toBeLessThanOrEqual(layout.bounds.left + layout.bounds.width)
      expect(point.y).toBeGreaterThanOrEqual(layout.bounds.top)
      expect(point.y).toBeLessThanOrEqual(layout.bounds.top + layout.bounds.height)
    }
    for (const node of graph.nodes) {
      const nodeBottom = node.y + flowNodeHeight(node)
      const labelCrosses = label.x + width / 2 > node.x && label.x - width / 2 < node.x + FLOW_CANVAS.nodeWidth
        && label.y + label.height / 2 > node.y && label.y - label.height / 2 < nodeBottom
      expect(labelCrosses, `${route.id} label crosses ${node.id}`).toBe(false)
      for (let index = 1; index < route.points.length; index += 1) {
        const from = route.points[index - 1]!
        const to = route.points[index]!
        expect(from.x === to.x || from.y === to.y).toBe(true)
        const crosses = from.x === to.x
          ? from.x > node.x && from.x < node.x + FLOW_CANVAS.nodeWidth
            && Math.max(from.y, to.y) > node.y && Math.min(from.y, to.y) < nodeBottom
          : from.y > node.y && from.y < nodeBottom
            && Math.max(from.x, to.x) > node.x && Math.min(from.x, to.x) < node.x + FLOW_CANVAS.nodeWidth
        expect(crosses, `${route.id} crosses ${node.id}`).toBe(false)
      }
    }
  }
  for (let left = 0; left < layout.routes.length; left += 1) {
    for (let right = left + 1; right < layout.routes.length; right += 1) {
      const a = layout.routes[left]!
      const b = layout.routes[right]!
      const aWidth = graph.edges.find(item => item.id === a.id)!.label.length * CANVAS_EDGE_LABEL.characterWidth
        + CANVAS_EDGE_LABEL.padding
      const bWidth = graph.edges.find(item => item.id === b.id)!.label.length * CANVAS_EDGE_LABEL.characterWidth
        + CANVAS_EDGE_LABEL.padding
      expect(Math.abs(a.label.x - b.label.x) >= (aWidth + bWidth) / 2
        || Math.abs(a.label.y - b.label.y) >= CANVAS_EDGE_LABEL.height,
      `${a.id} and ${b.id} labels overlap`).toBe(true)
    }
  }
}

describe('flow layout', () => {
  it('ranks nodes without overlapping boxes and minimises a crossing', () => {
    const layout = layoutFlow(graph)
    expect(layout.positions.size).toBe(graph.nodes.length)
    const positions = [...layout.positions.entries()]
    for (let left = 0; left < positions.length; left += 1) {
      for (let right = left + 1; right < positions.length; right += 1) {
        const [aId, a] = positions[left]!
        const [bId, b] = positions[right]!
        const aNode = graph.nodes.find(item => item.id === aId)!
        const bNode = graph.nodes.find(item => item.id === bId)!
        expect(Math.abs(a.x - b.x) >= FLOW_CANVAS.nodeWidth
          || a.y + flowNodeHeight(aNode) <= b.y
          || b.y + flowNodeHeight(bNode) <= a.y).toBe(true)
      }
    }
    expect(layout.positions.get('package')!.y).toBe(layout.positions.get('plan')!.y)
    expect(layout.positions.get('package')!.x).toBeLessThan(layout.positions.get('plan')!.x)
    expect(layout.positions.get('plan')!.x).toBeLessThan(layout.positions.get('implement')!.x)
    const direct = layout.routes.find(route => route.id === 'package:received')!
    expect(direct.points).toHaveLength(6)
    expect(direct.label.y).toBe(direct.points[2]!.y)
  })

  it('fits the default flow in the reference viewport at readable zoom', () => {
    expect(graph.nodes.length).toBeGreaterThanOrEqual(9)
    expect(graph.edges.length).toBeGreaterThanOrEqual(11)
    const layout = layoutFlow(graph)
    const insets = { left: FLOW_CANVAS.fitPadding, right: FLOW_CANVAS.fitPadding,
      top: FLOW_CANVAS.fitPadding, bottom: FLOW_CANVAS.fitPadding }
    const fit = calculateCanvasFit(layout.bounds,
      { width: FLOW_CANVAS.referenceWidth, height: FLOW_CANVAS.referenceHeight }, insets, FLOW_CANVAS.minZoom)
    const zoom = fit.zoom
    expect(zoom).toBeGreaterThanOrEqual(FLOW_CANVAS.minZoom)
    expect(FLOW_CANVAS.nodeTitleFontSize * zoom).toBeGreaterThanOrEqual(FLOW_CANVAS.minReadableTitleSize)
    expect(zoom).toBeCloseTo(Math.max(FLOW_CANVAS.minZoom, Math.min(
      (FLOW_CANVAS.referenceWidth - insets.left - insets.right) / layout.bounds.width,
      (FLOW_CANVAS.referenceHeight - insets.top - insets.bottom) / layout.bounds.height)))
    expect(layout.bounds.height * zoom).toBeGreaterThan(FLOW_CANVAS.referenceHeight * MIN_VERTICAL_FILL)
    const lastMain = layout.positions.get('integrate')!
    for (const id of ['repair', 'attention', 'package', 'cleanup']) {
      expect(layout.positions.get(id)!.x).toBeLessThanOrEqual(lastMain.x)
    }
    expect(layout.positions.get('repair')!.y).toBeLessThan(layout.positions.get('review')!.y)
    expect(layout.positions.get('attention')!.y).toBeGreaterThan(layout.positions.get('review')!.y)
  })

  it('places a defined Done terminal after the main path', () => {
    const withDone: NodeCanvasGraph = {
      nodes: graph.nodes.map(item => item.id === 'cleanup' ? { ...item, label: FLOW_COPY.doneNode } : item),
      edges: graph.edges,
    }
    expect(withDone.nodes.length).toBeGreaterThanOrEqual(9)
    const layout = layoutFlow(withDone)
    expect(layout.positions.get('cleanup')!.y).toBe(layout.positions.get('integrate')!.y)
    expect(layout.positions.get('cleanup')!.x).toBeGreaterThan(layout.positions.get('integrate')!.x)
  })

  it('keeps the default routes, labels and back lanes outside cards', () => {
    expect(graph.nodes.length).toBeGreaterThanOrEqual(9)
    expect(graph.edges.length).toBeGreaterThanOrEqual(11)
    const layout = layoutFlow(graph)
    expect(layout.routes.length).toBe(graph.edges.length)
    const placed: NodeCanvasGraph = {
      nodes: graph.nodes.map(node => ({ ...node, ...layout.positions.get(node.id)! })),
      edges: graph.edges,
    }
    expectGeometry(placed, layout)
    const back = layout.routes.filter(route => route.back)
    expect(back.length).toBeGreaterThan(0)
    expect(back.length).toBe(6)
    expect(new Set(back.map(route => route.points[2]!.y)).size).toBe(back.length)
    for (const route of back) {
      const left = Math.min(route.points[2]!.x, route.points[3]!.x)
      const right = Math.max(route.points[2]!.x, route.points[3]!.x)
      const spanned = placed.nodes.filter(node => node.x < right && node.x + FLOW_CANVAS.nodeWidth > left)
      expect(spanned.length).toBeGreaterThan(0)
      expect(route.label.y < Math.min(...spanned.map(node => node.y))
        || route.label.y > Math.max(...spanned.map(node => node.y + flowNodeHeight(node)))).toBe(true)
      const path = flowRoutePath(route.points)
      expect(path.match(/M /g)).toHaveLength(1)
      expect(path.match(/ Q /g)?.length).toBeGreaterThan(0)
    }
  })

  it('separates three overlapping back edges in a synthetic graph', () => {
    const placed: NodeCanvasGraph = {
      nodes: [node('package', []), node('plan', ['completed']), node('implement', ['failed']),
        node('review', ['retry'])].map((item, index) => ({ ...item,
        x: FLOW_CANVAS.fitPadding + index * (FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap),
        y: FLOW_CANVAS.mainRowY })),
      edges: [edge('plan', 'completed', 'package'), edge('implement', 'failed', 'package'),
        edge('review', 'retry', 'package')],
    }
    expect(placed.nodes.length).toBeGreaterThan(0)
    expect(placed.edges.length).toBe(3)
    const layout = routeFlow(placed)
    expect(layout.routes.length).toBe(placed.edges.length)
    expectGeometry(placed, layout)
    const back = layout.routes.filter(route => route.back)
    expect(back.length).toBeGreaterThan(0)
    expect(back.length).toBe(3)
    expect(new Set(back.map(route => route.points[2]!.y)).size).toBe(back.length)
    const laneYs = back.map(route => route.points[2]!.y).sort((left, right) => left - right)
    for (let index = 1; index < laneYs.length; index += 1) {
      expect(laneYs[index]! - laneYs[index - 1]!).toBe(FLOW_CANVAS.backLaneGap)
    }
    for (let left = 0; left < back.length; left += 1) {
      for (let right = left + 1; right < back.length; right += 1) {
        const a = back[left]!
        const b = back[right]!
        const overlap = Math.max(Math.min(a.points[2]!.x, a.points[3]!.x),
          Math.min(b.points[2]!.x, b.points[3]!.x))
          < Math.min(Math.max(a.points[2]!.x, a.points[3]!.x),
            Math.max(b.points[2]!.x, b.points[3]!.x))
        expect(overlap).toBe(true)
        expect(a.points[2]!.y).not.toBe(b.points[2]!.y)
      }
    }
  })

  it('sends a forward skip around the node rows', () => {
    const skip = { ...edge('package', 'received', 'integrate'), id: 'package:skip' }
    const layout = layoutFlow({ ...graph, edges: [...graph.edges, skip] })
    const route = layout.routes.find(item => item.id === skip.id)!
    expect(route.points).toHaveLength(6)
    const top = Math.min(...[...layout.positions.values()].map(point => point.y))
    const bottom = Math.max(...graph.nodes.map(node => layout.positions.get(node.id)!.y + flowNodeHeight(node)))
    expect(route.points[2]!.y < top || route.points[2]!.y > bottom).toBe(true)
  })

  it('sizes compact cards from their output rows', () => {
    const one = node('plan', ['completed'])
    const two = node('implement', ['completed', 'failed'])
    const three = node('repair', ['retry', 'exhausted', 'failed'])
    expect(flowNodeHeight(one)).toBe(FLOW_CANVAS.nodeHeight)
    expect(flowNodeHeight(two)).toBeGreaterThan(flowNodeHeight(one))
    expect(flowNodeHeight(three) - flowNodeHeight(two)).toBe(FLOW_CANVAS.nodeOutputPitch)
    expect(FLOW_CANVAS.nodeOutputTop + FLOW_CANVAS.nodeOutputPitch + FLOW_CANVAS.nodeBottomPadding)
      .toBeLessThanOrEqual(flowNodeHeight(two))
  })
})
