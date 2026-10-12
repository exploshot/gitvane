import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcCanvasMinimap from '@/components/molecules/GcCanvasMinimap.vue'
import GcCanvasControls from '@/components/molecules/GcCanvasControls.vue'
import type { ReviewCanvasMinimapNode } from '@/composables/useReviewConstellationLayout'
import { CANVAS_ARIA, CANVAS_MINIMAP } from '@/constants/canvas'
import { FLOW_COPY } from '@/constants/flows'
import { pointerEvent } from '@/tests/support/pointerEvents'

const CONTENT_WIDTH_PX = 1800
const CONTENT_HEIGHT_PX = 1200
const NODE_SIZE_PX = 100
const PRESS_X = 90
const PRESS_Y = 60
const VISIBLE_LEFT = 200
const VISIBLE_TOP = 100
const VISIBLE_WIDTH = 800
const VISIBLE_HEIGHT = 600
const POINTER_ID = 3

const scale = CANVAS_MINIMAP.width / CONTENT_WIDTH_PX

function node(id: string, x: number, y: number, priority: ReviewCanvasMinimapNode['priority']): ReviewCanvasMinimapNode {
  return { id, x, y, width: NODE_SIZE_PX, height: NODE_SIZE_PX, priority }
}

const nodes: readonly ReviewCanvasMinimapNode[] = [
  node('skim-neighbour', 0, 0, 'skim'),
  node('primary-neighbour', 10, 10, 'primary'),
  node('distant', 1000, 800, 'secondary'),
]

function minimap(contentWidth = CONTENT_WIDTH_PX, contentHeight = CONTENT_HEIGHT_PX) {
  return mount(GcCanvasMinimap, {
    props: {
      nodes,
      contentWidth,
      contentHeight,
      visibleRect: { left: VISIBLE_LEFT, top: VISIBLE_TOP, width: VISIBLE_WIDTH, height: VISIBLE_HEIGHT },
    },
  })
}

enableAutoUnmount(afterEach)

describe('GcCanvasMinimap', () => {
  it('buckets neighbouring nodes into one dot and keeps the highest priority of the bucket', () => {
    const wrapper = minimap()
    const dots = wrapper.findAll('[class^="minimap-dot"]')
    expect(nodes.length).toBeGreaterThan(dots.length)
    expect(dots).toHaveLength(2)
    expect(wrapper.findAll('.minimap-dot-primary')).toHaveLength(1)
    expect(wrapper.findAll('.minimap-dot-secondary')).toHaveLength(1)
    expect(wrapper.findAll('.minimap-dot-skim')).toHaveLength(0)
    expect(dots.every((dot) => dot.attributes('width') === `${Math.max(CANVAS_MINIMAP.dotSize, NODE_SIZE_PX * scale)}`)).toBe(true)
  })

  it('scales the viewport rectangle into minimap space', () => {
    const box = minimap().get('[data-minimap-viewport]')
    expect(box.attributes('x')).toBe(`${VISIBLE_LEFT * scale}`)
    expect(box.attributes('y')).toBe(`${VISIBLE_TOP * scale}`)
    expect(box.attributes('width')).toBe(`${VISIBLE_WIDTH * scale}`)
    expect(box.attributes('height')).toBe(`${VISIBLE_HEIGHT * scale}`)
  })

  it('keeps the selected card visible in its bucket and clips the viewport to the world', async () => {
    const wrapper = minimap()
    await wrapper.setProps({ selectedId: 'skim-neighbour', visibleRect: { left: -100, top: -100, width: 3000, height: 3000 } })
    expect(wrapper.findAll('.selected')).toHaveLength(1)
    expect(wrapper.get('.selected').classes()).toContain('minimap-dot-skim')
    const box = wrapper.get('[data-minimap-viewport]')
    expect(box.attributes('x')).toBe('0')
    expect(box.attributes('y')).toBe('0')
    expect(box.attributes('width')).toBe(`${CONTENT_WIDTH_PX * scale}`)
    expect(box.attributes('height')).toBe(`${CONTENT_HEIGHT_PX * scale}`)
  })

  it('asks the canvas to centre on the pressed point in layout coordinates', async () => {
    const wrapper = minimap()
    const surface = wrapper.get('.canvas-minimap-surface')
    const capture = vi.fn()
    Object.defineProperty(surface.element, 'setPointerCapture', { value: capture, configurable: true })
    surface.element.dispatchEvent(pointerEvent('pointerdown', { pointerId: POINTER_ID, clientX: PRESS_X, clientY: PRESS_Y, buttons: 1 }))
    await nextTick()
    expect(capture).toHaveBeenCalledWith(POINTER_ID)
    expect(wrapper.emitted('center')?.[0]).toEqual([{ x: PRESS_X / scale, y: PRESS_Y / scale }])
    surface.element.dispatchEvent(pointerEvent('pointermove', { pointerId: POINTER_ID, clientX: PRESS_X, clientY: PRESS_Y, buttons: 0 }))
    await nextTick()
    expect(wrapper.emitted('center')).toHaveLength(1)
  })

  it('places the minimap toggle in the shared controls', async () => {
    const wrapper = mount(GcCanvasControls, { props: { zoomPercent: 100, minimap: true, minimapOpen: false } })
    const toggle = wrapper.get(`[aria-label="${CANVAS_ARIA.minimapToggle}"]`)
    expect(toggle.attributes('aria-expanded')).toBe('false')
    await toggle.trigger('click')
    expect(wrapper.emitted('toggleMinimap')).toHaveLength(1)
    await wrapper.setProps({ minimapOpen: true })
    expect(toggle.attributes('aria-expanded')).toBe('true')
    expect(minimap().find('button').exists()).toBe(false)
  })

  it('uses one button size and titled icons for flow editing controls', () => {
    const wrapper = mount(GcCanvasControls, { props: {
      zoomPercent: 100, addNode: true, addNodeLabel: FLOW_COPY.creator,
      autoLayout: true, autoLayoutLabel: FLOW_COPY.autoLayout,
    } })
    const buttons = wrapper.findAll('.canvas-controls button')
    expect(buttons).toHaveLength(5)
    for (const button of buttons) {
      expect(button.classes()).toContain('h-gc-32')
      expect(button.attributes('title')).toBe(button.attributes('aria-label'))
      expect(button.find('svg').exists()).toBe(true)
    }
  })

  it('draws nothing when the canvas has no measured content', () => {
    const wrapper = minimap(0, 0)
    expect(wrapper.findAll('[class^="minimap-dot"]')).toHaveLength(0)
    expect(wrapper.get('[data-minimap-viewport]').attributes('width')).toBe('0')
  })
})
