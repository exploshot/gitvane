import { watch } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import {
  REVIEW_CANVAS_CENTER_MOTION_MS,
  REVIEW_CANVAS_FIT_PADDING_PX,
  REVIEW_CANVAS_FOCUS_INSETS,
  REVIEW_CANVAS_MIN_READABLE_ZOOM,
  REVIEW_CANVAS_ZOOM_MAX,
  REVIEW_CANVAS_ZOOM_MIN,
  REVIEW_CANVAS_ZOOM_STEP,
} from '@/constants/reviewCanvas'
import {
  calculateCanvasFit,
  isCanvasPanStart,
  canvasRectIntersects,
  useCanvasViewport,
} from '@/composables/useCanvasViewport'
import { CANVAS_MINIMAP, CANVAS_OVERLAY_INSET } from '@/constants/canvas'
import { FLOW_CANVAS } from '@/constants/flows'
import { pointerEvent } from '@/tests/support/pointerEvents'

class RecordingResizeObserver {
  readonly targets = new Set<Element>()
  constructor(readonly callback: ResizeObserverCallback) { instances.push(this) }
  observe(target: Element): void { this.targets.add(target) }
  unobserve(target: Element): void { this.targets.delete(target) }
  disconnect(): void { this.targets.clear() }
}

let instances: RecordingResizeObserver[] = []

describe('canvas fit math', () => {
  it('fits both axes with constant padding and reserves an expanded minimap', () => {
    const content = { width: 700, height: 300 }
    const host = { width: 900, height: 440 }
    const padding = FLOW_CANVAS.fitPadding
    const collapsed = calculateCanvasFit(content, host,
      { left: padding, right: padding, top: padding, bottom: padding }, FLOW_CANVAS.minZoom)
    const expanded = calculateCanvasFit(content, host, {
      left: padding, right: padding + CANVAS_MINIMAP.width + CANVAS_OVERLAY_INSET,
      top: padding, bottom: padding + CANVAS_MINIMAP.height + CANVAS_OVERLAY_INSET,
    }, FLOW_CANVAS.minZoom)
    expect(collapsed.zoom).toBeGreaterThan(expanded.zoom)
    expect(collapsed.offset.x).toBeGreaterThanOrEqual(padding)
    expect(collapsed.offset.x + content.width * collapsed.zoom).toBeLessThanOrEqual(host.width - padding)
    expect(expanded.offset.x + content.width * expanded.zoom)
      .toBeLessThanOrEqual(host.width - padding - CANVAS_MINIMAP.width - CANVAS_OVERLAY_INSET)
    expect(expanded.offset.y + content.height * expanded.zoom)
      .toBeLessThanOrEqual(host.height - padding - CANVAS_MINIMAP.height - CANVAS_OVERLAY_INSET)
  })

  it('anchors the entry at readable zoom when the graph cannot fit', () => {
    const content = { left: FLOW_CANVAS.fitPadding, top: 72, width: 1188, height: 409 }
    const host = { width: 620, height: 430 }
    const insets = { left: FLOW_CANVAS.fitPadding, right: FLOW_CANVAS.fitPadding,
      top: FLOW_CANVAS.fitPadding, bottom: FLOW_CANVAS.fitPadding }
    const fit = calculateCanvasFit(content, host, insets, FLOW_CANVAS.minZoom,
      REVIEW_CANVAS_ZOOM_MAX, content.left)
    expect(fit.zoom).toBe(FLOW_CANVAS.minZoom)
    expect(fit.offset.x + content.left * fit.zoom).toBe(insets.left)
    expect(fit.offset.y + (content.top + content.height / 2) * fit.zoom).toBe(host.height / 2)
    expect(fit.offset.x + (content.left + content.width) * fit.zoom).toBeGreaterThan(host.width)
  })

  it('clamps fit zoom to configured bounds', () => {
    const insets = { left: 0, right: 0, top: 0, bottom: 0 }
    expect(calculateCanvasFit({ width: 10000, height: 10000 }, { width: 100, height: 100 }, insets, 0.35).zoom).toBe(0.35)
    expect(calculateCanvasFit({ width: 10, height: 10 }, { width: 1000, height: 1000 }, insets, 0.35, 2).zoom).toBe(2)
  })

  it('anchors the first row when readable zoom makes the graph taller than the viewport', () => {
    const graphWidthPx = 28000
    const graphHeightPx = 2000
    const viewportWidthPx = 800
    const viewportHeightPx = 600
    const content = { width: graphWidthPx, height: graphHeightPx }
    const host = { width: viewportWidthPx, height: viewportHeightPx }
    const insets = { left: REVIEW_CANVAS_FIT_PADDING_PX, right: REVIEW_CANVAS_FIT_PADDING_PX,
      top: REVIEW_CANVAS_FIT_PADDING_PX, bottom: REVIEW_CANVAS_FIT_PADDING_PX }
    const fit = calculateCanvasFit(content, host, insets, REVIEW_CANVAS_MIN_READABLE_ZOOM)
    expect(fit.zoom).toBe(REVIEW_CANVAS_MIN_READABLE_ZOOM)
    expect(fit.offset.x).toBe(insets.left)
    expect(fit.offset.y).toBe(insets.top)
    expect(content.height * fit.zoom).toBeGreaterThan(host.height)
  })

  it('centers an off-origin content rectangle', () => {
    const fit = calculateCanvasFit({ left: 400, top: 100, width: 800, height: 400 },
      { width: 1000, height: 600 }, { left: 40, right: 40, top: 40, bottom: 40 })
    expect(fit.offset.x + 400 * fit.zoom).toBeCloseTo((1000 - 800 * fit.zoom) / 2)
    expect(fit.offset.y + 100 * fit.zoom).toBeCloseTo((600 - 400 * fit.zoom) / 2)
  })
})

function resize(target: Element, width: number, height: number): void {
  const matching = instances.filter((observer) => observer.targets.has(target))
  expect(matching.length).toBeGreaterThan(0)
  const entry = { target, contentRect: { width, height } } as ResizeObserverEntry
  for (const observer of matching) observer.callback([entry], observer as unknown as ResizeObserver)
}

let nextFrame = 0
const frames = new Map<number, FrameRequestCallback>()

function flushFrames(timestamp = 0): void {
  const pending = [...frames.values()]
  frames.clear()
  pending.forEach((callback) => callback(timestamp))
}

function wheelEvent(init: { deltaY: number; deltaX?: number; ctrlKey?: boolean; deltaMode?: number; clientX?: number; clientY?: number }): WheelEvent {
  return new WheelEvent('wheel', {
    deltaY: init.deltaY,
    deltaX: init.deltaX ?? 0,
    ctrlKey: init.ctrlKey ?? false,
    deltaMode: init.deltaMode ?? 0,
    clientX: init.clientX ?? 0,
    clientY: init.clientY ?? 0,
    bubbles: true,
    cancelable: true,
  })
}

function makeCanvasElement(): HTMLElement {
  const element = document.createElement('div')
  Object.defineProperty(element, 'setPointerCapture', { value: vi.fn() })
  return element
}

beforeEach(() => {
  instances = []
  nextFrame = 0
  frames.clear()
  vi.stubGlobal('ResizeObserver', RecordingResizeObserver)
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => { frames.set(++nextFrame, callback); return nextFrame })
  vi.stubGlobal('cancelAnimationFrame', (id: number) => { frames.delete(id) })
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('useCanvasViewport', () => {
  it('reports an empty visible rect before the first ResizeObserver measurement', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    viewport.attach(makeCanvasElement())
    expect(viewport.visibleRect.value.width).toBe(0)
    expect(viewport.visibleRect.value.height).toBe(0)
  })

  it('measures the host immediately so an opening canvas can fit before resize delivery', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    Object.defineProperty(element, 'getBoundingClientRect', { value: () => ({
      left: 0, top: 0, width: 800, height: 600, right: 800, bottom: 600, x: 0, y: 0,
      toJSON: () => undefined,
    }) })
    viewport.attach(element)
    expect(viewport.hostSize.value).toEqual({ width: 800, height: 600 })
    viewport.fitToView()
    expect(viewport.zoom.value).toBeLessThan(1)
    expect(viewport.offset.value.x).toBeGreaterThan(0)
    expect(viewport.offset.value.y).toBeGreaterThan(0)
  })

  it('anchors zoom at the pointer so the layout point under the cursor does not move', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    Object.defineProperty(element, 'getBoundingClientRect', { value: () => ({ left: 100, top: 50, width: 800, height: 600, right: 900, bottom: 650, x: 100, y: 50, toJSON: () => undefined }) })
    viewport.attach(element)
    resize(element, 800, 600)
    const pointer = { clientX: 500, clientY: 350 }
    const layoutBefore = {
      x: (pointer.clientX - 100 - viewport.offset.value.x) / viewport.zoom.value,
      y: (pointer.clientY - 50 - viewport.offset.value.y) / viewport.zoom.value,
    }
    viewport.zoomAt(1.5, pointer.clientX, pointer.clientY)
    const layoutAfter = {
      x: (pointer.clientX - 100 - viewport.offset.value.x) / viewport.zoom.value,
      y: (pointer.clientY - 50 - viewport.offset.value.y) / viewport.zoom.value,
    }
    expect(layoutAfter.x).toBeCloseTo(layoutBefore.x)
    expect(layoutAfter.y).toBeCloseTo(layoutBefore.y)
  })

  it('clamps zoom to REVIEW_CANVAS_ZOOM_MIN/MAX', () => {
    const viewport = useCanvasViewport(() => ({ width: 1000, height: 1000 }))
    viewport.setZoom(100)
    expect(viewport.zoom.value).toBe(REVIEW_CANVAS_ZOOM_MAX)
    viewport.setZoom(-5)
    expect(viewport.zoom.value).toBe(REVIEW_CANVAS_ZOOM_MIN)
  })

  it('coalesces N pointermove events into one reactive commit per frame', () => {
    const POINTERMOVE_COUNT = 20
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 800, 600)
    let writes = 0
    watch(viewport.offset, () => { writes += 1 }, { flush: 'sync' })
    element.dispatchEvent(pointerEvent('pointerdown', { pointerId: 1, clientX: 0, clientY: 0 }))
    for (let index = 1; index <= POINTERMOVE_COUNT; index += 1) {
      element.dispatchEvent(pointerEvent('pointermove', { pointerId: 1, clientX: -index * 10, clientY: 0 }))
    }
    expect(writes).toBe(0)
    flushFrames()
    expect(writes).toBe(1)
  })

  it('fits the whole layout bounding box with padding', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 2000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    viewport.fitToView()
    const expectedZoom = Math.min(
      (1000 - REVIEW_CANVAS_FIT_PADDING_PX * 2) / 4000,
      (800 - REVIEW_CANVAS_FIT_PADDING_PX * 2) / 2000,
    )
    expect(viewport.zoom.value).toBeCloseTo(expectedZoom)
    expect(viewport.offset.value.x).toBeCloseTo((1000 - 4000 * expectedZoom) / 2)
    expect(viewport.offset.value.y).toBeCloseTo((800 - 2000 * expectedZoom) / 2)
  })

  it('keeps a flow canvas readable when fitting content wider than the viewport', () => {
    const minimumReadableZoom = 0.85
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 1200 }), () => true, minimumReadableZoom)
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 600)
    viewport.fitToView()
    expect(viewport.zoom.value).toBe(minimumReadableZoom)
    expect(viewport.offset.value.x).toBe(REVIEW_CANVAS_FIT_PADDING_PX)
    expect(viewport.visibleRect.value.width).toBeCloseTo(1000 / minimumReadableZoom)
    viewport.zoomAt(0.1, 500, 300)
    expect(viewport.zoom.value).toBe(minimumReadableZoom)
  })

  it('fits the full graph below the readable floor when the expanded canvas is still too narrow', () => {
    const minimumReadableZoom = FLOW_CANVAS.minZoom
    const content = { left: FLOW_CANVAS.fitPadding, top: FLOW_CANVAS.fitPadding, width: 1188, height: 420 }
    const host = { width: 891, height: 339 }
    const insets = { left: FLOW_CANVAS.fitPadding, right: FLOW_CANVAS.fitPadding,
      top: FLOW_CANVAS.fitPadding, bottom: FLOW_CANVAS.fitPadding }
    const viewport = useCanvasViewport(() => content, () => true, minimumReadableZoom,
      () => insets, () => content)
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, host.width, host.height)
    viewport.fitToView(Number.EPSILON)
    expect(viewport.zoom.value).toBeLessThan(minimumReadableZoom)
    expect(viewport.offset.value.x + content.left * viewport.zoom.value).toBeGreaterThanOrEqual(insets.left)
    expect(viewport.offset.value.x + (content.left + content.width) * viewport.zoom.value)
      .toBeLessThanOrEqual(host.width - insets.right)
    expect(viewport.offset.value.y + content.top * viewport.zoom.value).toBeGreaterThanOrEqual(insets.top)
    expect(viewport.offset.value.y + (content.top + content.height) * viewport.zoom.value)
      .toBeLessThanOrEqual(host.height - insets.bottom)
  })

  it('supports keyboard pan and fit when the canvas has focus', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 1200 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 600)
    element.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))
    expect(viewport.offset.value.x).toBeLessThan(0)
    element.dispatchEvent(new KeyboardEvent('keydown', { key: '0', bubbles: true }))
    expect(viewport.zoom.value).toBeLessThan(1)
  })

  it('contains wheel input at the end of an in-card diff and pans only from the canvas background', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    const diff = document.createElement('div')
    diff.className = 'diff-viewport'
    Object.defineProperty(diff, 'scrollTop', { value: 0, writable: true })
    Object.defineProperty(diff, 'scrollHeight', { value: 400, writable: true })
    Object.defineProperty(diff, 'clientHeight', { value: 200, writable: true })
    const card = document.createElement('div')
    card.dataset.reviewCanvasNode = 'fixture'
    card.appendChild(diff)
    element.appendChild(card)
    const before = { ...viewport.offset.value }

    const midScroll = wheelEvent({ deltaY: 40 })
    diff.dispatchEvent(midScroll)
    expect(viewport.offset.value).toEqual(before)
    expect(midScroll.defaultPrevented).toBe(false)

    Object.defineProperty(diff, 'scrollTop', { value: 200, writable: true })
    const atScrollEnd = wheelEvent({ deltaY: 40 })
    diff.dispatchEvent(atScrollEnd)
    expect(viewport.offset.value).toEqual(before)
    expect(atScrollEnd.defaultPrevented).toBe(true)
    const background = wheelEvent({ deltaY: 40 })
    element.dispatchEvent(background)
    expect(viewport.offset.value.y).toBe(before.y - 40)
    expect(background.defaultPrevented).toBe(true)
  })

  it('scales page-mode wheel input by the canvas viewport dimensions', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)

    const pageScroll = wheelEvent({ deltaY: 1, deltaMode: 2 })
    element.dispatchEvent(pageScroll)

    expect(viewport.offset.value.y).toBe(-800)
    expect(pageScroll.defaultPrevented).toBe(true)
  })

  it('starts a pan only from canvas background or card chrome, never from diff text or interactive controls', () => {
    expect(isCanvasPanStart(null)).toBe(false)
    expect(isCanvasPanStart(document.createElement('div'))).toBe(true)
    expect(isCanvasPanStart(document.createElement('button'))).toBe(false)
    const diffLine = document.createElement('div')
    diffLine.className = 'diff-line'
    expect(isCanvasPanStart(diffLine)).toBe(false)

    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    const button = document.createElement('button')
    element.appendChild(button)
    button.dispatchEvent(pointerEvent('pointerdown', { pointerId: 3, clientX: 10, clientY: 10 }))
    button.dispatchEvent(pointerEvent('pointermove', { pointerId: 3, clientX: 100, clientY: 100 }))
    expect(viewport.isPanning.value).toBe(false)
  })

  it('reports two rects as intersecting only when they overlap', () => {
    const base = { left: 0, top: 0, width: 100, height: 100 }
    expect(canvasRectIntersects(base, { left: 50, top: 50, width: 100, height: 100 })).toBe(true)
    expect(canvasRectIntersects(base, { left: 100, top: 100, width: 100, height: 100 })).toBe(false)
    expect(canvasRectIntersects(base, { left: 200, top: 200, width: 10, height: 10 })).toBe(false)
  })

  it('clamps oversized content to the viewport edges', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    viewport.panBy(-1_000_000, -1_000_000)
    expect(viewport.offset.value).toEqual({ x: 1000 - 4000, y: 800 - 3000 })
    viewport.panBy(1_000_000, 1_000_000)
    expect(viewport.offset.value).toEqual({ x: 0, y: 0 })
  })

  it('keeps content smaller than the viewport centered on both axes', () => {
    const viewport = useCanvasViewport(() => ({ width: 400, height: 300 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    expect(viewport.offset.value).toEqual({ x: 300, y: 250 })
    viewport.panBy(-1_000_000, 1_000_000)
    expect(viewport.offset.value).toEqual({ x: 300, y: 250 })
    viewport.centerOn({ left: 0, top: 0, width: 100, height: 100 }, false, true)
    expect(viewport.offset.value).toEqual({ x: 300, y: 250 })
    resize(element, 800, 600)
    expect(viewport.offset.value).toEqual({ x: 200, y: 150 })
  })

  it('keeps smaller content centered after shrinking the viewport during animated centering', () => {
    const contentSize = { width: 400, height: 300 }
    const initialSize = { width: 1000, height: 800 }
    const shrunkSize = { width: 800, height: 600 }
    const expectedOffset = { x: 200, y: 150 }
    let elapsed = 0
    vi.stubGlobal('performance', { now: () => elapsed })
    vi.stubGlobal('matchMedia', vi.fn().mockReturnValue({ matches: false }))
    const viewport = useCanvasViewport(() => contentSize)
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, initialSize.width, initialSize.height)
    viewport.centerOn({ left: 0, top: 0, ...contentSize }, true, true)
    expect(frames.size).toBe(1)

    elapsed = REVIEW_CANVAS_CENTER_MOTION_MS / 2
    flushFrames()
    expect(frames.size).toBe(1)
    resize(element, shrunkSize.width, shrunkSize.height)
    expect(viewport.offset.value).toEqual(expectedOffset)

    elapsed = REVIEW_CANVAS_CENTER_MOTION_MS
    flushFrames()
    flushFrames()
    expect(viewport.offset.value).toEqual(expectedOffset)
    expect(frames.size).toBe(0)
  })

  it('does not move the viewport when the target is already fully visible', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    const before = { ...viewport.offset.value }
    viewport.centerOn({ left: 10, top: 10, width: 20, height: 20 }, false)
    expect(viewport.offset.value).toEqual(before)
  })

  it('centers a focused card inside the available stage with header and pager margins', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 800, 600)
    const card = { left: 0, top: 0, width: 520, height: 480 }
    const population = [card]
    expect(population.length).toBeGreaterThan(0)
    viewport.centerOn(card, false, true, REVIEW_CANVAS_FOCUS_INSETS)
    const left = viewport.offset.value.x + card.left * viewport.zoom.value
    const top = viewport.offset.value.y + card.top * viewport.zoom.value
    expect(left).toBeGreaterThanOrEqual(REVIEW_CANVAS_FOCUS_INSETS.left)
    expect(top).toBeGreaterThanOrEqual(REVIEW_CANVAS_FOCUS_INSETS.top)
    expect(left + card.width * viewport.zoom.value).toBeLessThanOrEqual(800 - REVIEW_CANVAS_FOCUS_INSETS.right)
    expect(top + card.height * viewport.zoom.value).toBeLessThanOrEqual(600 - REVIEW_CANVAS_FOCUS_INSETS.bottom)
    expect(left + card.width * viewport.zoom.value / 2).toBeCloseTo(
      REVIEW_CANVAS_FOCUS_INSETS.left + (800 - REVIEW_CANVAS_FOCUS_INSETS.left - REVIEW_CANVAS_FOCUS_INSETS.right) / 2,
    )
  })

  it('reduces zoom to keep an expanded card fully in view', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 800, 600)
    const expanded = { left: 2500, top: 1800, width: 1100, height: 900 }
    const population = [expanded]
    expect(population.length).toBeGreaterThan(0)
    viewport.centerOn(expanded, false, true, REVIEW_CANVAS_FOCUS_INSETS)
    expect(viewport.zoom.value).toBeLessThan(1)
    const visible = viewport.visibleRect.value
    expect(expanded.left).toBeGreaterThanOrEqual(visible.left + REVIEW_CANVAS_FOCUS_INSETS.left / viewport.zoom.value)
    expect(expanded.top).toBeGreaterThanOrEqual(visible.top + REVIEW_CANVAS_FOCUS_INSETS.top / viewport.zoom.value)
    expect(expanded.left + expanded.width).toBeLessThanOrEqual(visible.left + visible.width - REVIEW_CANVAS_FOCUS_INSETS.right / viewport.zoom.value)
    expect(expanded.top + expanded.height).toBeLessThanOrEqual(visible.top + visible.height - REVIEW_CANVAS_FOCUS_INSETS.bottom / viewport.zoom.value)
  })

  it('keeps an oversized focused card readable in a narrow viewport', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }),
      () => true, REVIEW_CANVAS_MIN_READABLE_ZOOM)
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 360, 240)
    const expanded = { left: 2500, top: 1800, width: 1100, height: 900 }
    viewport.centerOn(expanded, false, true, REVIEW_CANVAS_FOCUS_INSETS)
    expect(viewport.zoom.value).toBe(REVIEW_CANVAS_MIN_READABLE_ZOOM)
    expect(expanded.height * viewport.zoom.value).toBeGreaterThan(240)
    expect(viewport.offset.value.x + (expanded.left + expanded.width / 2) * viewport.zoom.value)
      .toBeCloseTo(REVIEW_CANVAS_FOCUS_INSETS.left + (360 - REVIEW_CANVAS_FOCUS_INSETS.left - REVIEW_CANVAS_FOCUS_INSETS.right) / 2)
  })

  it('lets a review keyboard handler own ArrowDown without panning the canvas', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 800, 600)
    viewport.panBy(0, -200)
    const before = { ...viewport.offset.value }
    viewport.setKeyboardEnabled(false)
    const events = [new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true })]
    expect(events.length).toBeGreaterThan(0)
    element.dispatchEvent(events[0]!)
    expect(events[0]?.defaultPrevented).toBe(false)
    expect(viewport.offset.value).toEqual(before)
  })

  it('centers instantly when prefers-reduced-motion is active', () => {
    vi.stubGlobal('matchMedia', vi.fn().mockReturnValue({ matches: true }))
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    viewport.centerOn({ left: 3000, top: 2000, width: 100, height: 100 }, true)
    expect(frames.size).toBe(0)
    expect(viewport.offset.value.x).not.toBe(0)
  })
})

describe('large canvas fit and native zoom regressions', () => {
  it('fits content wider than the manual minimum zoom can display', () => {
    const size = { width: 16000, height: 12000 }
    const viewport = useCanvasViewport(() => size)
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 800, 600)
    viewport.fitToView()
    expect(viewport.zoom.value).toBeGreaterThan(0)
    expect(viewport.zoom.value).toBeLessThan(REVIEW_CANVAS_ZOOM_MIN)
    expect(size.width * viewport.zoom.value).toBeLessThanOrEqual(800 - 2 * REVIEW_CANVAS_FIT_PADDING_PX)
    expect(size.height * viewport.zoom.value).toBeLessThanOrEqual(600 - 2 * REVIEW_CANVAS_FIT_PADDING_PX)
    expect(viewport.offset.value.x).toBeGreaterThanOrEqual(REVIEW_CANVAS_FIT_PADDING_PX)
    expect(viewport.offset.value.y).toBeGreaterThanOrEqual(REVIEW_CANVAS_FIT_PADDING_PX)
    const fit = viewport.zoom.value
    viewport.zoomAt(REVIEW_CANVAS_ZOOM_STEP, 400, 300)
    expect(viewport.zoom.value).toBeGreaterThan(fit)
    viewport.zoomAt(1 / REVIEW_CANVAS_ZOOM_STEP, 400, 300)
    expect(viewport.zoom.value).toBeCloseTo(fit)
  })

  it('lands exactly on native zoom from either direction and then continues past it', () => {
    const viewport = useCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 800, 600)
    viewport.setZoom(REVIEW_CANVAS_ZOOM_MIN)
    const upward: number[] = []
    for (let step = 0; step < 12; step += 1) {
      viewport.zoomAt(REVIEW_CANVAS_ZOOM_STEP, 400, 300)
      upward.push(viewport.zoom.value)
    }
    expect(upward.length).toBeGreaterThan(1)
    expect(upward).toContain(1)
    expect(viewport.zoom.value).toBeGreaterThan(1)
    viewport.setZoom(REVIEW_CANVAS_ZOOM_MAX)
    const downward: number[] = []
    for (let step = 0; step < 8; step += 1) {
      viewport.zoomAt(1 / REVIEW_CANVAS_ZOOM_STEP, 400, 300)
      downward.push(viewport.zoom.value)
    }
    expect(downward.length).toBeGreaterThan(1)
    expect(downward).toContain(1)
    expect(viewport.zoom.value).toBeLessThan(1)
  })
})
