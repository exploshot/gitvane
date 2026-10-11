import { describe, expect, it } from 'vitest'
import { FLOW_CANVAS, FLOW_COPY } from '@/constants/flows'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import { calculateCanvasFit } from '@/composables/useCanvasViewport'
import { flowNodeHeight, flowRoutePath, layoutFlow } from '@/composables/flowLayout'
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
    expect(direct.points).toHaveLength(2)
    expect(direct.points[0]!.y).toBe(direct.points[1]!.y)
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

  it('keeps routes and labels inside the scene, with retry above the main row', () => {
    expect(graph.nodes.length).toBeGreaterThanOrEqual(9)
    expect(graph.edges.length).toBeGreaterThanOrEqual(11)
    const layout = layoutFlow(graph)
    const retry = layout.routes.find(route => route.id === 'repair:retry')!
    const top = Math.min(...[...layout.positions.values()].map(point => point.y))
    expect(retry.back).toBe(true)
    expect(retry.points.some(point => point.y < top)).toBe(true)
    const back = layout.routes.filter(route => route.back)
    expect(back.length).toBeGreaterThanOrEqual(3)
    const lanes = back.map(route => route.points[2]!.y)
    expect(new Set(lanes).size).toBe(back.length)
    for (let left = 0; left < back.length; left += 1) {
      for (let right = left + 1; right < back.length; right += 1) {
        const a = back[left]!
        const b = back[right]!
        const overlaps = a.points[2]!.y === b.points[2]!.y
          && Math.max(Math.min(a.points[2]!.x, a.points[3]!.x), Math.min(b.points[2]!.x, b.points[3]!.x))
            < Math.min(Math.max(a.points[2]!.x, a.points[3]!.x), Math.max(b.points[2]!.x, b.points[3]!.x))
        expect(overlaps, `${a.id} shares a lane with ${b.id}`).toBe(false)
      }
    }
    for (const route of layout.routes) {
      for (const point of route.points) {
        expect(point.x).toBeGreaterThanOrEqual(0)
        expect(point.y).toBeGreaterThanOrEqual(0)
        expect(point.x).toBeLessThanOrEqual(layout.width)
        expect(point.y).toBeLessThanOrEqual(layout.height)
      }
      const edge = graph.edges.find(item => item.id === route.id)!
      const width = edge.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding
      for (const node of graph.nodes) {
        const point = layout.positions.get(node.id)!
        const overlaps = route.label.x + width / 2 > point.x
          && route.label.x - width / 2 < point.x + FLOW_CANVAS.nodeWidth
          && route.label.y + CANVAS_EDGE_LABEL.height / 2 > point.y
          && route.label.y - CANVAS_EDGE_LABEL.height / 2 < point.y + flowNodeHeight(node)
        expect(overlaps).toBe(false)
      }
    }
    for (let left = 0; left < layout.routes.length; left += 1) {
      for (let right = left + 1; right < layout.routes.length; right += 1) {
        const a = layout.routes[left]!
        const b = layout.routes[right]!
        const aLabel = graph.edges.find(item => item.id === a.id)!.label
        const bLabel = graph.edges.find(item => item.id === b.id)!.label
        const width = (aLabel.length + bLabel.length) * CANVAS_EDGE_LABEL.characterWidth / 2 + CANVAS_EDGE_LABEL.padding
        expect(Math.abs(a.label.x - b.label.x) >= width
          || Math.abs(a.label.y - b.label.y) >= CANVAS_EDGE_LABEL.height).toBe(true)
      }
    }
  })

  it('uses one rounded path and one midpoint label per back edge, with longer spans farther out', () => {
    expect(graph.edges.length).toBeGreaterThanOrEqual(11)
    const layout = layoutFlow(graph)
    const back = layout.routes.filter(route => route.back)
    expect(back.length).toBeGreaterThanOrEqual(5)
    for (const route of back) {
      const path = flowRoutePath(route.points)
      expect(path.match(/M /g)).toHaveLength(1)
      expect(path.match(/ Q /g)?.length).toBeGreaterThan(0)
      expect(route.label.x).toBe((route.points[2]!.x + route.points[3]!.x) / 2)
      expect(route.label.y).toBe(route.points[2]!.y)
    }
    const byId = new Map(back.map(route => [route.id, route]))
    expect(byId.get('integrate:failed')!.label.y).toBeLessThan(byId.get('repair:retry')!.label.y)
    expect(byId.get('review:changes_needed')!.label.y).toBeGreaterThan(byId.get('repair:exhausted')!.label.y)
    for (const route of back) {
      const edge = graph.edges.find(item => item.id === route.id)!
      const halfWidth = (edge.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding) / 2
      for (const other of layout.routes.filter(item => item.id !== route.id)) {
        for (let index = 1; index < other.points.length; index += 1) {
          const from = other.points[index - 1]!
          const to = other.points[index]!
          const intersects = from.x === to.x
            ? Math.abs(from.x - route.label.x) < halfWidth
              && Math.max(from.y, to.y) > route.label.y - CANVAS_EDGE_LABEL.height / 2
              && Math.min(from.y, to.y) < route.label.y + CANVAS_EDGE_LABEL.height / 2
            : Math.abs(from.y - route.label.y) < CANVAS_EDGE_LABEL.height / 2
              && Math.max(from.x, to.x) > route.label.x - halfWidth
              && Math.min(from.x, to.x) < route.label.x + halfWidth
          expect(intersects, `${route.id} label intersects ${other.id}`).toBe(false)
        }
      }
    }
  })

  it('routes every default edge outside unrelated node cards', () => {
    expect(graph.nodes.length).toBeGreaterThanOrEqual(9)
    expect(graph.edges.length).toBeGreaterThanOrEqual(11)
    const layout = layoutFlow(graph)
    for (const route of layout.routes) {
      const edge = graph.edges.find(item => item.id === route.id)!
      for (const node of graph.nodes.filter(item => item.id !== edge.from && item.id !== edge.to)) {
        const position = layout.positions.get(node.id)!
        for (let index = 1; index < route.points.length; index += 1) {
          const from = route.points[index - 1]!
          const to = route.points[index]!
          const crosses = from.x === to.x
            ? from.x > position.x && from.x < position.x + FLOW_CANVAS.nodeWidth
              && Math.max(from.y, to.y) > position.y && Math.min(from.y, to.y) < position.y + flowNodeHeight(node)
            : from.y === to.y
              && from.y > position.y && from.y < position.y + flowNodeHeight(node)
              && Math.max(from.x, to.x) > position.x && Math.min(from.x, to.x) < position.x + FLOW_CANVAS.nodeWidth
          expect(crosses, `${route.id} crosses ${node.id}`).toBe(false)
        }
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
