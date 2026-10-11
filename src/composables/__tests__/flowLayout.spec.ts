import { describe, expect, it } from 'vitest'
import { FLOW_CANVAS, FLOW_COPY } from '@/constants/flows'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import { calculateCanvasFit } from '@/composables/useCanvasViewport'
import { flowNodeHeight, flowRoutePath, layoutFlow, routeFlow } from '@/composables/flowLayout'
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

function expectGeometry(graph: NodeCanvasGraph, layout: ReturnType<typeof routeFlow>): void {
  expect(graph.nodes.length).toBeGreaterThan(0)
  expect(layout.routes.length).toBeGreaterThan(0)
  const labels = layout.routes.flatMap(route => route.label === undefined ? [] : [route.label])
  for (const route of layout.routes) {
    expect(route.points.length).toBeGreaterThan(1)
    const label = route.label
    if (label !== undefined) {
      const edge = graph.edges.find(item => item.id === route.id)!
      const width = edge.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding
      expect(label.width).toBe(width)
      expect(label.height).toBe(CANVAS_EDGE_LABEL.height)
      expect(label.x - width / 2).toBeGreaterThanOrEqual(layout.bounds.left)
      expect(label.x + width / 2).toBeLessThanOrEqual(layout.bounds.left + layout.bounds.width)
      expect(label.y - label.height / 2).toBeGreaterThanOrEqual(layout.bounds.top)
      expect(label.y + label.height / 2).toBeLessThanOrEqual(layout.bounds.top + layout.bounds.height)
    }
    for (const point of route.points) {
      expect(point.x).toBeGreaterThanOrEqual(layout.bounds.left)
      expect(point.x).toBeLessThanOrEqual(layout.bounds.left + layout.bounds.width)
      expect(point.y).toBeGreaterThanOrEqual(layout.bounds.top)
      expect(point.y).toBeLessThanOrEqual(layout.bounds.top + layout.bounds.height)
    }
    for (const node of graph.nodes) {
      const nodeBottom = node.y + flowNodeHeight(node)
      if (label !== undefined) {
        const labelCrosses = label.x + label.width / 2 > node.x && label.x - label.width / 2 < node.x + FLOW_CANVAS.nodeWidth
          && label.y + label.height / 2 > node.y && label.y - label.height / 2 < nodeBottom
        expect(labelCrosses, `${route.id} label crosses ${node.id}`).toBe(false)
      }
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
  for (let left = 0; left < labels.length; left += 1) {
    for (let right = left + 1; right < labels.length; right += 1) {
      const a = labels[left]!
      const b = labels[right]!
      expect(Math.abs(a.x - b.x) >= (a.width + b.width) / 2
        || Math.abs(a.y - b.y) >= CANVAS_EDGE_LABEL.height,
      `labels ${left} and ${right} overlap`).toBe(true)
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
    expect(direct.points).toHaveLength(4)
    expect(direct.label).toBeUndefined()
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

  it('keeps the default routes and merged back lane outside cards', () => {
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
    expect(back.length).toBe(2)
    expect(new Set(back.map(route => route.points[2]!.y)).size).toBeLessThanOrEqual(3)
    expect(new Set(back.map(route => route.points[2]!.y)).size).toBe(1)
    expect(back[0]!.points.slice(3)).toEqual(back[1]!.points.slice(3))
    expect(layout.routes.filter(route => route.label !== undefined)).toHaveLength(0)
    for (const route of back) {
      const left = Math.min(route.points[2]!.x, route.points[3]!.x)
      const right = Math.max(route.points[2]!.x, route.points[3]!.x)
      const spanned = placed.nodes.filter(node => node.x < right && node.x + FLOW_CANVAS.nodeWidth > left)
      expect(spanned.length).toBeGreaterThan(0)
      expect(route.points[2]!.y > Math.max(...spanned.map(node => node.y + flowNodeHeight(node)))).toBe(true)
      const path = flowRoutePath(route.points)
      expect(path.match(/M /g)).toHaveLength(1)
      expect(path.match(/ Q /g)?.length).toBeGreaterThan(0)
    }
  })

  it('merges back edges with a shared target into one lane trunk', () => {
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
    expect(new Set(back.map(route => route.points[2]!.y)).size).toBe(1)
    expect(back.every(route => route.points.slice(3).every((point, index) =>
      point.x === back[0]!.points[index + 3]!.x && point.y === back[0]!.points[index + 3]!.y))).toBe(true)
  })

  it('routes adjacent forward edges inside the node band', () => {
    expect(graph.nodes.length).toBe(9)
    expect(graph.edges.length).toBe(11)
    const layout = layoutFlow(graph)
    const ids = ['package:received', 'plan:completed', 'implement:completed',
      'review:accepted', 'harvest:completed']
    expect(ids).toHaveLength(5)
    const top = Math.min(...[...layout.positions.values()].map(point => point.y))
    const bottom = Math.max(...graph.nodes.map(item => layout.positions.get(item.id)!.y + flowNodeHeight(item)))
    for (const id of ids) {
      const route = layout.routes.find(item => item.id === id)!
      expect(route.back).toBe(false)
      expect(route.points).toHaveLength(4)
      expect(route.points.every(point => point.y >= top && point.y <= bottom)).toBe(true)
    }
    for (const id of ['repair:retry', 'repair:exhausted', 'integrate:passed']) {
      const route = layout.routes.find(item => item.id === id)!
      expect(route.back).toBe(false)
      expect(route.points[1]!.x).toBeGreaterThan(route.points[0]!.x)
      expect(route.points[2]!.x).toBe(route.points[1]!.x)
      expect(route.points.every(point => point.y >= top && point.y <= bottom)).toBe(true)
    }
  })

  it('orders nested back-edge spans without crossings', () => {
    const ids = ['package', 'plan', 'implement', 'review', 'harvest']
    expect(ids).toHaveLength(5)
    const placed: NodeCanvasGraph = {
      nodes: ids.map((id, index) => ({ ...node(id, id === 'review' ? ['retry']
        : id === 'harvest' ? ['failed'] : []),
      x: FLOW_CANVAS.fitPadding + index * (FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap),
      y: FLOW_CANVAS.mainRowY })),
      edges: [edge('review', 'retry', 'implement'), edge('harvest', 'failed', 'plan')],
    }
    expect(placed.edges).toHaveLength(2)
    const layout = routeFlow(placed)
    expectGeometry(placed, layout)
    const short = layout.routes.find(route => route.id === 'review:retry')!
    const long = layout.routes.find(route => route.id === 'harvest:failed')!
    expect(short.back).toBe(true)
    expect(long.back).toBe(true)
    expect(short.points[2]!.y).toBeLessThan(long.points[2]!.y)
    expect(short.points[2]!.x).toBeLessThan(long.points[2]!.x)
    expect(short.points[3]!.x).toBeGreaterThan(long.points[3]!.x)
    for (let first = 1; first < short.points.length; first += 1) {
      for (let second = 1; second < long.points.length; second += 1) {
        const a = short.points[first - 1]!
        const b = short.points[first]!
        const c = long.points[second - 1]!
        const d = long.points[second]!
        const crosses = a.x === b.x && c.y === d.y
          ? a.x > Math.min(c.x, d.x) && a.x < Math.max(c.x, d.x)
            && c.y > Math.min(a.y, b.y) && c.y < Math.max(a.y, b.y)
          : a.y === b.y && c.x === d.x
            && c.x > Math.min(a.x, b.x) && c.x < Math.max(a.x, b.x)
            && a.y > Math.min(c.y, d.y) && a.y < Math.max(c.y, d.y)
        expect(crosses).toBe(false)
      }
    }
  })

  it('labels an edge when its source port has no visible label', () => {
    const placed: NodeCanvasGraph = {
      nodes: [node('plan', []), node('implement', [])].map((item, index) => ({ ...item,
        x: FLOW_CANVAS.fitPadding + index * (FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap),
        y: FLOW_CANVAS.mainRowY })),
      edges: [edge('plan', 'hidden', 'implement')],
    }
    expect(placed.nodes).toHaveLength(2)
    expect(placed.edges).toHaveLength(1)
    const layout = routeFlow(placed)
    expectGeometry(placed, layout)
    const label = layout.routes[0]!.label
    expect(label).toBeDefined()
    expect(label!.x).toBeGreaterThan(placed.nodes[0]!.x + FLOW_CANVAS.nodeWidth)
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
