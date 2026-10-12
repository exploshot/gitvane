import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import { flowNodeHeight, layoutFlow } from '@/composables/flowLayout'
import { canvasPixelRatio } from '@/composables/interfaceScale'
import { CANVAS_ARIA, CANVAS_KEYBOARD, CANVAS_MINIMAP, CANVAS_OVERLAY_INSET } from '@/constants/canvas'
import { FLOW_CANVAS, FLOW_INSPECTOR_COLLAPSED_WIDTH_PX, FLOW_INSPECTOR_WIDTH_PX } from '@/constants/flows'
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

function builtInGraph(): NodeCanvasGraph {
  const definitions = [
    ['package', 'package.received', ['received']], ['plan', 'agents.plan', ['completed']],
    ['implement', 'agents.run', ['completed', 'failed']],
    ['review', 'agents.review', ['accepted', 'changes_needed']],
    ['repair', 'control.retry', ['retry', 'exhausted']], ['attention', 'control.attention', []],
    ['harvest', 'delivery.harvest', ['completed']],
    ['integrate', 'delivery.integrate', ['passed', 'failed']], ['cleanup', 'delivery.cleanup', []],
  ] as const
  const nodes: NodeCanvasGraph['nodes'] = definitions.map(([id, subtitle, outcomes]) => ({
    id, label: id, subtitle, icon: '', x: 0, y: 0, state: 'idle', input: true,
    outputs: outcomes.map(outcome => ({ id: outcome, label: outcome })), problems: [],
  }))
  const connections = [
    ['package', 'received', 'plan'], ['plan', 'completed', 'implement'],
    ['implement', 'completed', 'review'], ['implement', 'failed', 'repair'],
    ['review', 'accepted', 'harvest'], ['review', 'changes_needed', 'repair'],
    ['repair', 'retry', 'implement'], ['repair', 'exhausted', 'attention'],
    ['harvest', 'completed', 'integrate'], ['integrate', 'passed', 'cleanup'],
    ['integrate', 'failed', 'repair'],
  ] as const
  const edges: NodeCanvasGraph['edges'] = connections.map(([from, port, to]) => ({
    id: `${from}:${port}`, from, port, to, label: port, taken: false,
  }))
  const layout = layoutFlow({ nodes, edges })
  return { nodes: nodes.map(node => ({ ...node, ...layout.positions.get(node.id)! })), edges }
}

function stageTransform(style: string): { x: number; y: number; zoom: number } {
  const match = /translate\(([-\d.]+)px, ([-\d.]+)px\) scale\(([-\d.]+)\)/.exec(style)
  expect(match).not.toBeNull()
  return { x: Number(match![1]), y: Number(match![2]), zoom: Number(match![3]) }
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
    expect(wrapper.get('.canvas-edge-label').text()).toBe('received')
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

  it('draws a forward arrow and labels the back edge', () => {
    const data = graph()
    const edges = [...data.edges, { id: 'worker:failed', from: 'worker', port: 'failed', to: 'start', label: 'failed', taken: false }]
    expect(edges).toHaveLength(2)
    const wrapper = mount(GcNodeCanvas, { props: { graph: { ...data, edges }, mode: 'view', selectedId: null } })
    expect(wrapper.findAll('.node-canvas-wire')).toHaveLength(edges.length)
    const forward = wrapper.get('[data-edge-id="start:received"]')
    expect(forward.attributes('marker-end')).toBe('url(#flow-canvas-arrow)')
    expect(forward.attributes('d')).toContain(`L ${data.nodes[1]!.x} ${data.nodes[1]!.y + FLOW_CANVAS.nodeOutputTop}`)
    expect(wrapper.findAll('.canvas-edge-label')).toHaveLength(edges.length)
    expect(wrapper.findAll('.canvas-edge-label').map(label => label.text())).toEqual(edges.map(edge => edge.label))
    expect(wrapper.get('[data-node="worker"] .node-canvas-output-label:last-child').text()).toBe('failed')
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

  it.each([
    { viewportWidth: 1280, viewportHeight: 800 },
    { viewportWidth: 1024, viewportHeight: 700 },
  ])('fits every built-in node after collapsing the inspector at $viewportWidth x $viewportHeight', async ({ viewportWidth, viewportHeight }) => {
    const frameChromeWidth = 93
    const frameChromeHeight = 361
    const data = builtInGraph()
    expect(data.nodes.length).toBeGreaterThan(0)
    expect(data.nodes).toHaveLength(9)
    expect(data.edges).toHaveLength(11)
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
    const wrapper = mount(GcNodeCanvas, { props: { graph: data, mode: 'view', selectedId: null, inspectorOpen: true } })
    const host = wrapper.get('[data-ui="node-canvas"]').element
    const observer = observers.find(item => item.element === host)
    expect(observer).toBeDefined()
    const height = viewportHeight - frameChromeHeight
    const openWidth = viewportWidth - frameChromeWidth - FLOW_INSPECTOR_WIDTH_PX
    observer!.callback([{ target: host, contentRect: { width: openWidth, height } } as ResizeObserverEntry], {} as ResizeObserver)
    await nextTick()
    expect(wrapper.emitted('collapseInspector')?.length).toBeGreaterThan(0)
    await wrapper.setProps({ inspectorOpen: false })
    const width = viewportWidth - frameChromeWidth - FLOW_INSPECTOR_COLLAPSED_WIDTH_PX
    observer!.callback([{ target: host, contentRect: { width, height } } as ResizeObserverEntry], {} as ResizeObserver)
    await nextTick()
    const { x, y, zoom } = stageTransform(wrapper.get('.node-canvas-stage').attributes('style') ?? '')
    const geometryTolerance = 0.5 / canvasPixelRatio() + 0.001
    expect(zoom).toBeGreaterThan(0)
    expect(zoom).toBeLessThanOrEqual(FLOW_CANVAS.minZoom)
    for (const node of data.nodes) {
      expect(x + node.x * zoom).toBeGreaterThanOrEqual(FLOW_CANVAS.fitPadding - geometryTolerance)
      expect(y + node.y * zoom).toBeGreaterThanOrEqual(FLOW_CANVAS.fitPadding - geometryTolerance)
      expect(x + (node.x + FLOW_CANVAS.nodeWidth) * zoom).toBeLessThanOrEqual(width - FLOW_CANVAS.fitPadding + geometryTolerance)
      expect(y + (node.y + flowNodeHeight(node)) * zoom).toBeLessThanOrEqual(height - FLOW_CANVAS.fitPadding + geometryTolerance)
    }
    expect(wrapper.find('.node-canvas-minimap').exists()).toBe(false)
    await wrapper.get(`[aria-label="${CANVAS_ARIA.minimapToggle}"]`).trigger('click')
    await wrapper.get(`[aria-label="${CANVAS_ARIA.zoomToFit}"]`).trigger('click')
    expect(wrapper.find('.node-canvas-minimap').exists()).toBe(true)
    const withMinimap = stageTransform(wrapper.get('.node-canvas-stage').attributes('style') ?? '')
    for (const node of data.nodes) {
      expect(withMinimap.x + (node.x + FLOW_CANVAS.nodeWidth) * withMinimap.zoom)
        .toBeLessThanOrEqual(width - FLOW_CANVAS.fitPadding - CANVAS_MINIMAP.width - CANVAS_OVERLAY_INSET + geometryTolerance)
      expect(withMinimap.y + (node.y + flowNodeHeight(node)) * withMinimap.zoom)
        .toBeLessThanOrEqual(height - FLOW_CANVAS.fitPadding - CANVAS_MINIMAP.height - CANVAS_OVERLAY_INSET + geometryTolerance)
    }
    const fittedStyle = wrapper.get('.node-canvas-stage').attributes('style')
    await wrapper.get('[data-ui="node-canvas"]').trigger('keydown', { key: CANVAS_KEYBOARD.fitKey })
    expect(wrapper.get('.node-canvas-stage').attributes('style')).toBe(fittedStyle)
    wrapper.unmount()
    vi.unstubAllGlobals()
  })

  it('reserves measured toolbar space when fit would place a node under it', async () => {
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
    const toolbar = wrapper.get('.node-canvas-tools').element
    const hostSize = { width: 1000, height: 400 }
    const overlay = { left: 0, top: 200, width: 400, height: 200 }
    vi.spyOn(host, 'getBoundingClientRect').mockReturnValue({ ...hostSize, left: 0, top: 0 } as DOMRect)
    vi.spyOn(toolbar, 'getBoundingClientRect').mockReturnValue(overlay as DOMRect)
    const observer = observers.find(item => item.element === host)
    expect(observer).toBeDefined()
    observer!.callback([{ target: host, contentRect: hostSize } as ResizeObserverEntry], {} as ResizeObserver)
    await nextTick()
    const style = wrapper.get('.node-canvas-stage').attributes('style')
    expect(style).toBeDefined()
    const { x, y, zoom } = stageTransform(style!)
    expect(data.nodes.length).toBeGreaterThan(0)
    for (const node of data.nodes) {
      expect(x + node.x * zoom).toBeGreaterThanOrEqual(FLOW_CANVAS.fitPadding)
      expect(x + (node.x + FLOW_CANVAS.nodeWidth) * zoom).toBeLessThanOrEqual(hostSize.width - FLOW_CANVAS.fitPadding)
      expect(y + (node.y + flowNodeHeight(node)) * zoom).toBeLessThanOrEqual(overlay.top - FLOW_CANVAS.fitPadding)
    }
    wrapper.unmount()
    vi.unstubAllGlobals()
  })

})
