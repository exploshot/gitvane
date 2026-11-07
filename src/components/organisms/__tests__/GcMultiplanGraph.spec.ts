import { mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import GcMultiplanGraph from '@/components/organisms/GcMultiplanGraph.vue'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import { MULTIPLAN_GRAPH, MULTIPLAN_GRAPH_COPY } from '@/constants/multiplanGraph'
import { MULTIPLAN_REPOSITORY_COPY, multiplanRepositoryLabel } from '@/constants/multiplanRepository'
import { multiplanGraph, multiplanGraphEdge } from '@/tests/support/multiplanGraphFixtures'
import { multiplanPr, multiplanQuestion } from '@/tests/support/multiplanFixtures'
import { pointerEvent } from '@/tests/support/pointerEvents'

let wrappers: VueWrapper[] = []

function render(props: Partial<InstanceType<typeof GcMultiplanGraph>['$props']> = {}) {
  const wrapper = mount(GcMultiplanGraph, { global: { plugins: [createPinia()] }, props: { graph: multiplanGraph(), ...props }, attachTo: document.body })
  wrappers.push(wrapper)
  return wrapper
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class {
    observe() {}
    disconnect() {}
  })
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1024)
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(480)
})

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('GcMultiplanGraph', () => {
  it('extends the existing lane renderer and preserves every typed node and edge', () => {
    const graph = multiplanGraph()
    const wrapper = render({ graph, selectedKey: 'b' })
    const nodes = wrapper.findAll('[data-multiplan-pr]')
    const edges = wrapper.findAll('[data-multiplan-edge]')
    expect(nodes.length).toBeGreaterThan(1)
    expect(edges.length).toBeGreaterThan(1)
    expect(wrapper.findComponent(GcStackLaneGraph).exists()).toBe(true)
    expect(nodes).toHaveLength(graph.nodes.length)
    expect(edges).toHaveLength(graph.blockingEdges.length + graph.relatesEdges.length)
    expect(wrapper.get('[data-multiplan-pr="b"]').attributes('aria-pressed')).toBe('true')
    expect(wrapper.get('[data-multiplan-pr="a"]').classes()).toContain('is-merged')
    expect(wrapper.get('[data-multiplan-pr="d"]').classes()).toContain('is-loose')
    expect(wrapper.get('[data-multiplan-edge="ab"]').attributes('marker-end')).toContain('-stack)')
    expect(wrapper.get('[data-multiplan-edge="bc"]').attributes('marker-end')).toContain('-production)')
    expect(wrapper.get('[data-multiplan-edge="dc"]').attributes('marker-end')).toBeUndefined()
    expect(wrapper.get('[data-multiplan-edge="bc"]').classes()).toContain('is-critical')
    expect(wrapper.text()).toContain(MULTIPLAN_GRAPH_COPY.unknownMinutes(1))
  })

  it('dims unrelated nodes and edges for hover and keyboard focus', async () => {
    const wrapper = render()
    await wrapper.get('[data-multiplan-pr="b"]').trigger('mouseenter')
    const highlighted = wrapper.findAll('[data-multiplan-pr].is-highlighted')
    expect(highlighted.length).toBeGreaterThan(1)
    expect(highlighted.map((node) => node.attributes('data-multiplan-pr')).sort()).toEqual(['a', 'b', 'c'])
    expect(wrapper.get('[data-multiplan-pr="d"]').classes()).toContain('is-dimmed')
    expect(wrapper.get('[data-multiplan-pr="e"]').classes()).toContain('is-dimmed')
    expect(wrapper.get('[data-multiplan-edge="dc"]').classes()).toContain('is-dimmed')
    await wrapper.get('[data-multiplan-pr="b"]').trigger('mouseleave')
    await wrapper.get('[data-multiplan-pr="b"]').trigger('focus')
    expect(wrapper.get('[data-multiplan-edge="ab"]').classes()).toContain('is-highlighted')
  })

  it('moves along dependency edges and opens the selected identity with Enter', async () => {
    const wrapper = render({ selectedKey: 'b' })
    await wrapper.get('[data-multiplan-pr="b"]').trigger('keydown', { key: 'ArrowRight' })
    expect(document.activeElement).toBe(wrapper.get('[data-multiplan-pr="c"]').element)
    await wrapper.get('[data-multiplan-pr="c"]').trigger('keydown', { key: 'Enter' })
    expect(wrapper.emitted('select-pr')).toEqual([['c']])
    expect(wrapper.findAll('[data-multiplan-pr][tabindex="0"]')).toHaveLength(1)
    await wrapper.get('[data-multiplan-pr="d"]').trigger('click')
    expect(wrapper.emitted('select-pr')?.at(-1)).toEqual(['d'])
  })

  it('counts only open questions and keeps an unavailable repository node usable', () => {
    const graph = multiplanGraph()
    graph.nodes[0]!.repositoryState = { kind: 'unavailable', reason: 'missing' }
    const questions = ['open', 'suggested', 'answered', 'withdrawn'].map((state, index) => multiplanQuestion({ id: `question-${index}`, prId: 'a', state: state as 'open' | 'suggested' | 'answered' | 'withdrawn' }))
    const wrapper = render({ graph, questions })
    const nodes = wrapper.findAll('[data-multiplan-pr]')
    expect(nodes.length).toBeGreaterThan(1)
    expect(nodes).toHaveLength(graph.nodes.length)
    const node = wrapper.get('[data-multiplan-pr="a"]')
    expect(node.get('[data-count-badge]').text()).toBe('1')
    expect(node.find('[aria-label="1 open questions"]').exists()).toBe(true)
    expect(node.find(`[aria-label="${MULTIPLAN_GRAPH_COPY.unavailable(multiplanRepositoryLabel(graph.nodes[0]!), MULTIPLAN_REPOSITORY_COPY.missing)}"]`).exists()).toBe(true)
    expect(wrapper.emitted('invalid-graph')).toBeUndefined()
  })

  it('tabs through disconnected nodes in both directions without trapping boundary focus', async () => {
    const graph = multiplanGraph()
    graph.nodes = graph.nodes.slice(0, 3)
    graph.blockingEdges = []
    graph.relatesEdges = []
    graph.criticalPath = null
    const wrapper = render({ graph })
    const nodes = wrapper.findAll<HTMLButtonElement>('[data-multiplan-pr]')
    expect(nodes).toHaveLength(3)
    expect(nodes).toHaveLength(graph.nodes.length)
    const first = wrapper.get<HTMLButtonElement>('[data-multiplan-pr="a"]')
    first.element.focus()
    await nextTick()
    const tab = async (shiftKey = false, ctrlKey = false) => {
      const event = new KeyboardEvent('keydown', { key: 'Tab', shiftKey, ctrlKey, bubbles: true, cancelable: true })
      document.activeElement!.dispatchEvent(event)
      await nextTick()
      return event
    }
    expect((await tab(true)).defaultPrevented).toBe(false)
    expect((await tab(false, true)).defaultPrevented).toBe(false)
    expect((await tab()).defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(wrapper.get('[data-multiplan-pr="b"]').element)
    await wrapper.get('[data-multiplan-pr="b"]').trigger('keydown', { key: 'Enter' })
    expect(wrapper.emitted('select-pr')).toEqual([['b']])
    expect((await tab()).defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(wrapper.get('[data-multiplan-pr="c"]').element)
    expect((await tab()).defaultPrevented).toBe(false)
    expect((await tab(true)).defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(wrapper.get('[data-multiplan-pr="b"]').element)
    expect((await tab(true)).defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(first.element)
    expect(wrapper.findAll('[data-multiplan-pr][tabindex="0"]')).toHaveLength(1)
  })

  it('shows reported cycle edges without attempting geometry or an inline error alert', () => {
    const graph = multiplanGraph()
    graph.blockingEdges.push(multiplanGraphEdge('ba', 'b', 'a', 'stack'))
    graph.blockingCycle = { edgeIds: ['ab', 'ba'] }
    const wrapper = render({ graph })
    const edges = wrapper.findAll('[data-cycle-edge]')
    expect(edges.length).toBeGreaterThan(1)
    expect(edges.map((edge) => edge.attributes('data-cycle-edge'))).toEqual(graph.blockingCycle.edgeIds)
    expect(wrapper.findComponent(GcStackLaneGraph).exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('delegates invalid graph errors to the parent without rendering an error banner', () => {
    const graph = multiplanGraph()
    graph.blockingEdges[0]!.fromPrId = 'missing'
    const wrapper = render({ graph })
    expect(wrapper.emitted('invalid-graph')).toEqual([[MULTIPLAN_GRAPH_COPY.invalidGraph]])
    expect(wrapper.findComponent(GcStackLaneGraph).exists()).toBe(false)
    expect(wrapper.text()).not.toContain(MULTIPLAN_GRAPH_COPY.invalidGraph)
  })

  it('fits at container width, bounds zoom and restores fit after zooming', async () => {
    const wrapper = render()
    await nextTick()
    const initial = wrapper.get('output').text()
    const zoomIn = wrapper.get(`[aria-label="${MULTIPLAN_GRAPH_COPY.zoomIn}"]`)
    await zoomIn.trigger('click')
    expect(wrapper.get('output').text()).not.toBe(initial)
    const fit = wrapper.findAll('button').find((button) => button.text() === MULTIPLAN_GRAPH_COPY.fit)!
    await fit.trigger('click')
    expect(wrapper.get('output').text()).toBe(initial)
    const viewport = wrapper.get('.multiplan-graph__viewport')
    const scroll = new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: -10000, clientX: 200, clientY: 100 })
    viewport.element.dispatchEvent(scroll)
    await nextTick()
    expect(scroll.defaultPrevented).toBe(false)
    expect(wrapper.get('output').text()).toBe(initial)
    const zoom = new WheelEvent('wheel', { bubbles: true, cancelable: true, ctrlKey: true, deltaY: -10000, clientX: 200, clientY: 100 })
    viewport.element.dispatchEvent(zoom)
    await nextTick()
    expect(zoom.defaultPrevented).toBe(true)
    expect(wrapper.get('output').text()).toBe(MULTIPLAN_GRAPH_COPY.zoom(MULTIPLAN_GRAPH.maxScale))
    expect(zoomIn.attributes('disabled')).toBeDefined()
    viewport.element.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, ctrlKey: true, deltaY: 10000, clientX: 200, clientY: 100 }))
    await nextTick()
    expect(wrapper.get('output').text()).toBe(MULTIPLAN_GRAPH_COPY.zoom(MULTIPLAN_GRAPH.minScale))
    expect(wrapper.get(`[aria-label="${MULTIPLAN_GRAPH_COPY.zoomOut}"]`).attributes('disabled')).toBeDefined()
  })

  it('keeps pan and zoom across snapshots with unchanged topology and refits a changed one', async () => {
    const wrapper = render({ selectedKey: 'b' })
    await nextTick()
    const fitted = wrapper.get('output').text()
    await wrapper.get(`[aria-label="${MULTIPLAN_GRAPH_COPY.zoomIn}"]`).trigger('click')
    const zoomed = wrapper.get('output').text()
    const transform = () => wrapper.get('.multiplan-graph__transform').attributes('style')
    const inspected = transform()
    expect(zoomed).not.toBe(fitted)
    const reread = multiplanGraph()
    expect(reread.nodes.length).toBeGreaterThan(1)
    reread.nodes[1]!.title = 'Service, reranked'
    reread.criticalPath = null
    await wrapper.setProps({ graph: reread, selectedKey: 'c' })
    await nextTick()
    expect(wrapper.get('output').text()).toBe(zoomed)
    expect(transform()).toBe(inspected)
    expect(wrapper.get('[data-multiplan-pr="c"]').attributes('aria-pressed')).toBe('true')
    const grown = multiplanGraph()
    grown.nodes.push(multiplanPr({ id: 'f', key: '#6', groupId: 'delivery', title: 'Follow-up' }))
    grown.blockingEdges.push(multiplanGraphEdge('cf', 'c', 'f', 'production'))
    await wrapper.setProps({ graph: grown })
    await nextTick()
    expect(wrapper.findAll('[data-multiplan-pr]')).toHaveLength(grown.nodes.length)
    expect(wrapper.get('output').text()).not.toBe(zoomed)
  })

  it('pans blank canvas and releases pointer capture without dragging a PR node', async () => {
    const wrapper = render()
    await nextTick()
    const viewport = wrapper.get('.multiplan-graph__viewport')
    const capture = vi.fn()
    const release = vi.fn()
    Object.defineProperties(viewport.element, {
      setPointerCapture: { value: capture },
      releasePointerCapture: { value: release },
      hasPointerCapture: { value: () => true },
    })
    const initial = wrapper.get('.multiplan-graph__transform').attributes('style')
    wrapper.get('[data-multiplan-pr="a"]').element.dispatchEvent(pointerEvent('pointerdown', { button: 0, pointerId: 1, clientX: 10, clientY: 20 }))
    await nextTick()
    expect(capture).not.toHaveBeenCalled()
    expect(wrapper.get('.multiplan-graph__transform').attributes('style')).toBe(initial)
    viewport.element.dispatchEvent(pointerEvent('pointerdown', { button: 0, pointerId: 1, clientX: 10, clientY: 20 }))
    viewport.element.dispatchEvent(pointerEvent('pointermove', { pointerId: 1, clientX: 120, clientY: 130 }))
    await nextTick()
    expect(capture).toHaveBeenCalledOnce()
    expect(capture).toHaveBeenCalledWith(1)
    expect(wrapper.get('.multiplan-graph__transform').attributes('style')).not.toBe(initial)
    expect(viewport.classes()).toContain('is-panning')
    viewport.element.dispatchEvent(pointerEvent('pointerup', { pointerId: 1, clientX: 120, clientY: 130 }))
    await nextTick()
    expect(release).toHaveBeenCalledOnce()
    expect(release).toHaveBeenCalledWith(1)
    expect(viewport.classes()).not.toContain('is-panning')
    const settled = wrapper.get('.multiplan-graph__transform').attributes('style')
    viewport.element.dispatchEvent(pointerEvent('pointermove', { pointerId: 1, clientX: 220, clientY: 230 }))
    await nextTick()
    expect(wrapper.get('.multiplan-graph__transform').attributes('style')).toBe(settled)
  })
})
