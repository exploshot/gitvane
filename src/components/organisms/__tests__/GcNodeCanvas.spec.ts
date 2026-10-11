import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import { flowNodeHeight } from '@/composables/flowLayout'
import { CANVAS_ARIA } from '@/constants/canvas'
import { FLOW_CANVAS } from '@/constants/flows'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

function graph(): NodeCanvasGraph {
  return {
    nodes: [
      { id: 'start', label: 'Start', subtitle: 'package.received', icon: '◈', x: 0, y: 0, state: 'idle', input: false, outputs: [{ id: 'received', label: 'received' }], problems: [] },
      { id: 'worker', label: 'Worker', subtitle: 'agents.run', icon: '◆', x: 256, y: 0, state: 'idle', input: true, outputs: [{ id: 'completed', label: 'completed' }, { id: 'failed', label: 'failed' }], problems: [] },
    ],
    edges: [{ id: 'start:received', from: 'start', port: 'received', to: 'worker', label: 'received', taken: false }],
  }
}

async function pointer(element: Element, type: string, options: MouseEventInit): Promise<void> {
  element.dispatchEvent(new MouseEvent(type, { bubbles: true, ...options }))
  await nextTick()
}

describe('GcNodeCanvas', () => {
  it('connects an outcome port to an input port', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await pointer(wrapper.get('[data-node="start"] [data-output="received"]').element, 'pointerdown', { clientX: 100, clientY: 50 })
    await pointer(wrapper.get('[data-input-id="worker"]').element, 'pointerup', { clientX: 256, clientY: 50 })
    expect(wrapper.emitted('connect')).toEqual([['start', 'received', 'worker']])
  })

  it('opens the node creator from a port and inserts onto that port', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await wrapper.get('[data-node="start"] [data-output="received"]').trigger('click')
    expect(wrapper.find('[data-ui="flow.node-creator"]').exists()).toBe(true)
    await wrapper.get('[data-type="agents.plan"]').trigger('click')
    expect(wrapper.emitted('insert')?.[0]?.slice(0, 1)).toEqual(['agents.plan'])
    expect(wrapper.emitted('insert')?.[0]?.slice(-2)).toEqual(['start', 'received'])
  })

  it('drops a node type onto the canvas without a connection', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await wrapper.get('[data-ui="node-canvas"]').trigger('drop', {
      clientX: 64, clientY: 48, dataTransfer: { getData: () => 'agents.plan' },
    })
    expect(wrapper.emitted('insert')).toEqual([['agents.plan', 64, 48, null, null]])
  })

  it('snaps a dragged node to the grid', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await pointer(wrapper.get('[data-node="worker"]').element, 'pointerdown', { button: 0, clientX: 0, clientY: 0 })
    await pointer(wrapper.get('[data-ui="node-canvas"]').element, 'pointermove', { clientX: 19, clientY: 0 })
    await pointer(wrapper.get('[data-ui="node-canvas"]').element, 'pointerup', { clientX: 19, clientY: 0 })
    expect(wrapper.emitted('move')).toEqual([[['worker'], 16, 0]])
  })

  it('requests the inspector on node double-click', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await wrapper.get('[data-node="worker"]').trigger('dblclick')
    expect(wrapper.emitted('focus')).toEqual([['worker']])
  })

  it('multi-selects with Shift-click and a canvas selection box', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await wrapper.get('[data-node="start"]').trigger('click')
    await wrapper.get('[data-node="worker"]').trigger('click', { shiftKey: true })
    expect(wrapper.emitted('selection')?.at(-1)?.[0]).toEqual(['start', 'worker'])
    await pointer(wrapper.get('svg.node-canvas-wires').element, 'pointerdown', { button: 0, clientX: 0, clientY: 0 })
    await pointer(wrapper.get('[data-ui="node-canvas"]').element, 'pointermove', { clientX: 500, clientY: 120 })
    await pointer(wrapper.get('[data-ui="node-canvas"]').element, 'pointerup', { clientX: 500, clientY: 120 })
    expect(wrapper.emitted('selection')?.at(-1)?.[0]).toEqual(['start', 'worker'])
  })

  it('starts a selection box from empty viewport space', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await pointer(wrapper.get('[data-ui="node-canvas"]').element, 'pointerdown', { button: 0, clientX: 0, clientY: 0 })
    await pointer(wrapper.get('[data-ui="node-canvas"]').element, 'pointermove', { clientX: 500, clientY: 120 })
    await pointer(wrapper.get('[data-ui="node-canvas"]').element, 'pointerup', { clientX: 500, clientY: 120 })
    expect(wrapper.emitted('selection')?.at(-1)?.[0]).toEqual(['start', 'worker'])
  })

  it('deletes a selected connection with Delete', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await wrapper.get('[data-edge="start:received"]').trigger('click')
    await wrapper.get('[data-ui="node-canvas"]').trigger('keydown', { key: 'Delete' })
    expect(wrapper.emitted('deleteEdge')).toEqual([['start:received']])
  })

  it('shows validation marking on an invalid node', () => {
    const invalid = graph()
    const nodes = invalid.nodes.map(node => node.id === 'worker' ? { ...node, problems: ['missing edge'] } : node)
    expect(nodes).toHaveLength(2)
    const wrapper = mount(GcNodeCanvas, { props: { graph: { ...invalid, nodes }, mode: 'edit', selectedId: null } })
    expect(wrapper.find('[data-node="worker"].invalid').exists()).toBe(true)
  })

  it('marks an edge with an undeclared outcome', () => {
    const invalid = graph()
    const edges = invalid.edges.map(edge => ({ ...edge, port: 'unknown' }))
    expect(edges).toHaveLength(1)
    const wrapper = mount(GcNodeCanvas, { props: { graph: { ...invalid, edges }, mode: 'edit', selectedId: null } })
    expect(wrapper.find('.node-canvas-wire.invalid').exists()).toBe(true)
  })

  it('marks duplicate connections from one outcome', () => {
    const invalid = graph()
    const edges = [...invalid.edges, { ...invalid.edges[0]!, id: 'duplicate' }]
    expect(edges).toHaveLength(2)
    const wrapper = mount(GcNodeCanvas, { props: { graph: { ...invalid, edges }, mode: 'edit', selectedId: null } })
    expect(wrapper.findAll('.node-canvas-wire.invalid')).toHaveLength(2)
  })

  it('inserts a dropped node type onto an output port', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'edit', selectedId: null } })
    await wrapper.get('[data-node="start"] [data-output="received"]').trigger('drop', {
      dataTransfer: { getData: () => 'agents.plan' },
    })
    expect(wrapper.emitted('insert')?.[0]?.slice(0, 1)).toEqual(['agents.plan'])
    expect(wrapper.emitted('insert')?.[0]?.slice(-2)).toEqual(['start', 'received'])
  })

  it('keeps read-only mode selectable and without editor ports', async () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'view', selectedId: null } })
    expect(wrapper.find('.node-canvas-port').exists()).toBe(false)
    expect(wrapper.findAll('.node-canvas-output-label')).toHaveLength(3)
    expect(wrapper.get('[data-node="worker"]').attributes('style')).toContain(`height: ${flowNodeHeight(graph().nodes[1]!)}px`)
    expect(wrapper.find('.node-canvas-state').exists()).toBe(false)
    expect(wrapper.find('.node-canvas-wire-label').exists()).toBe(false)
    expect(wrapper.find('[data-ui="flow.add-node"]').exists()).toBe(false)
    expect(wrapper.find('[aria-label="Auto layout"]').exists()).toBe(false)
    await wrapper.get('[data-node="worker"]').trigger('click')
    await wrapper.get('[data-ui="node-canvas"]').trigger('keydown', { key: 'Delete' })
    expect(wrapper.emitted('select')).toEqual([['worker']])
    expect(wrapper.emitted('deleteNodes')).toBeUndefined()
  })

  it('shows a node state when a run supplies one', () => {
    const data = graph()
    const nodes = data.nodes.map(node => node.id === 'worker' ? { ...node, state: 'running' as const } : node)
    expect(nodes).toHaveLength(data.nodes.length)
    const wrapper = mount(GcNodeCanvas, { props: { graph: { ...data, nodes }, mode: 'view', selectedId: null } })
    expect(wrapper.findAll('.node-canvas-state')).toHaveLength(1)
    expect(wrapper.get('.node-canvas-state').text()).toBe('running')
  })

  it('draws a forward arrow and labels a rounded back edge', () => {
    const data = graph()
    data.edges.push({ id: 'worker:failed', from: 'worker', port: 'failed', to: 'start', label: 'failed', taken: false })
    expect(data.edges).toHaveLength(2)
    const wrapper = mount(GcNodeCanvas, { props: { graph: data, mode: 'view', selectedId: null } })
    expect(wrapper.findAll('.node-canvas-wire')).toHaveLength(data.edges.length)
    const forward = wrapper.get('[data-edge-id="start:received"]')
    expect(forward.attributes('marker-end')).toBe('url(#flow-canvas-arrow)')
    expect(forward.attributes('d')).toContain(`L ${data.nodes[1]!.x} ${data.nodes[1]!.y + FLOW_CANVAS.nodeOutputTop}`)
    expect(wrapper.get('.node-canvas-wire-label').text()).toBe('failed')
    expect(wrapper.get('.node-canvas-wire-label').attributes('style')).toContain('left:')
  })

  it('names and titles every canvas control', () => {
    const wrapper = mount(GcNodeCanvas, { props: { graph: graph(), mode: 'view', selectedId: null } })
    const labels = [CANVAS_ARIA.zoomOut, CANVAS_ARIA.zoomToFit, CANVAS_ARIA.zoomIn, CANVAS_ARIA.minimapToggle]
    expect(labels).toHaveLength(4)
    for (const label of labels) expect(wrapper.get(`[aria-label="${label}"]`).attributes('title')).toBe(label)
  })

  it('fits once the host measures both dimensions and refits a changed graph', async () => {
    const observers: { callback: ResizeObserverCallback; element: Element | null }[] = []
    class MeasuredObserver {
      readonly entry: { callback: ResizeObserverCallback; element: Element | null }
      constructor(callback: ResizeObserverCallback) {
        this.entry = { callback, element: null }
        observers.push(this.entry)
      }
      observe(element: Element): void { this.entry.element = element }
      disconnect(): void { this.entry.element = null }
    }
    vi.stubGlobal('ResizeObserver', MeasuredObserver)
    const data = graph()
    const wrapper = mount(GcNodeCanvas, { props: { graph: data, mode: 'view', selectedId: null } })
    const host = wrapper.get('[data-ui="node-canvas"]').element
    const observer = observers.find(item => item.element === host)
    expect(observer).toBeDefined()
    expect(wrapper.get('.node-canvas-stage').attributes('style')).toContain('scale(1)')
    observer!.callback([{ target: host, contentRect: { width: 1000, height: 400 } } as ResizeObserverEntry], {} as ResizeObserver)
    await nextTick()
    const fitted = wrapper.get('.node-canvas-stage').attributes('style')
    expect(fitted).not.toContain('scale(1)')
    await wrapper.get('[aria-label="Zoom in"]').trigger('click')
    const interacted = wrapper.get('.node-canvas-stage').attributes('style')
    expect(interacted).not.toBe(fitted)
    observer!.callback([{ target: host, contentRect: { width: 900, height: 400 } } as ResizeObserverEntry], {} as ResizeObserver)
    await nextTick()
    expect(wrapper.get('.node-canvas-stage').attributes('style')).toBe(interacted)
    await wrapper.setProps({ graph: { ...data, nodes: data.nodes.map(node => ({ ...node, x: node.x + 300 })) } })
    await nextTick()
    expect(wrapper.get('.node-canvas-stage').attributes('style')).not.toBe(fitted)
    wrapper.unmount()
    vi.unstubAllGlobals()
  })

})
