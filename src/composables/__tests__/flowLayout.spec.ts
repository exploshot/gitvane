import { describe, expect, it } from 'vitest'
import { FLOW_CANVAS } from '@/constants/flows'
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
import { layoutFlow } from '@/composables/flowLayout'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

const node = (id: string, outcomes: string[]): NodeCanvasGraph['nodes'][number] => ({
  id, label: id, subtitle: id, icon: '', x: 0, y: 0, state: 'idle', input: true,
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
    const positions = [...layout.positions.values()]
    for (let left = 0; left < positions.length; left += 1) {
      for (let right = left + 1; right < positions.length; right += 1) {
        const a = positions[left]!
        const b = positions[right]!
        expect(Math.abs(a.x - b.x) >= FLOW_CANVAS.nodeWidth || Math.abs(a.y - b.y) >= FLOW_CANVAS.nodeHeight).toBe(true)
      }
    }
    expect(layout.positions.get('package')!.x).toBeLessThan(layout.positions.get('plan')!.x)
    expect(layout.positions.get('plan')!.x).toBeLessThan(layout.positions.get('implement')!.x)
  })

  it('keeps routes and labels inside the scene, with retry above the main row', () => {
    expect(graph.nodes.length).toBeGreaterThanOrEqual(9)
    expect(graph.edges.length).toBeGreaterThanOrEqual(11)
    const layout = layoutFlow(graph)
    const retry = layout.routes.find(route => route.id === 'repair:retry')!
    const top = Math.min(...[...layout.positions.values()].map(point => point.y))
    expect(retry.back).toBe(true)
    expect(retry.points.some(point => point.y < top)).toBe(true)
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
          && route.label.y - CANVAS_EDGE_LABEL.height / 2 < point.y + FLOW_CANVAS.nodeHeight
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
})
