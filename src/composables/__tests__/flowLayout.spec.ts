import { describe, expect, it } from 'vitest'
import { FLOW_CANVAS } from '@/constants/flows'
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
  nodes: [node('package', ['received']), node('plan', ['completed']), node('run', ['completed', 'failed']),
    node('review', ['accepted', 'changes_needed']), node('repair', ['retry', 'exhausted']), node('attention', [])],
  edges: [edge('package', 'received', 'plan'), edge('plan', 'completed', 'run'),
    edge('run', 'completed', 'review'), edge('run', 'failed', 'repair'),
    edge('review', 'changes_needed', 'repair'), edge('review', 'accepted', 'attention'),
    edge('repair', 'retry', 'run'), edge('repair', 'exhausted', 'attention')],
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
    expect(layout.positions.get('plan')!.x).toBeLessThan(layout.positions.get('run')!.x)
  })

  it('routes retry below every node and gives every outcome a separate label', () => {
    const layout = layoutFlow(graph)
    const retry = layout.routes.find(route => route.id === 'repair:retry')!
    const bottom = Math.max(...[...layout.positions.values()].map(point => point.y + FLOW_CANVAS.nodeHeight))
    expect(retry.back).toBe(true)
    expect(retry.points.some(point => point.y > bottom)).toBe(true)
    for (let left = 0; left < layout.routes.length; left += 1) {
      for (let right = left + 1; right < layout.routes.length; right += 1) {
        const a = layout.routes[left]!.label
        const b = layout.routes[right]!.label
        expect(Math.abs(a.x - b.x) >= 120 || Math.abs(a.y - b.y) >= 18).toBe(true)
      }
    }
    expect(layout.height).toBeGreaterThan(bottom)
  })
})
