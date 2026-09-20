import { watch } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import {
  REVIEW_CANVAS_FIT_PADDING_PX,
  REVIEW_CANVAS_ZOOM_MAX,
  REVIEW_CANVAS_ZOOM_MIN,
} from '@/constants/reviewCanvas'
import {
  isReviewCanvasPanStart,
  reviewCanvasRectIntersects,
  useReviewCanvasViewport,
} from '@/composables/useReviewCanvasViewport'

class RecordingResizeObserver {
  readonly targets = new Set<Element>()
  constructor(readonly callback: ResizeObserverCallback) { instances.push(this) }
  observe(target: Element): void { this.targets.add(target) }
  unobserve(target: Element): void { this.targets.delete(target) }
  disconnect(): void { this.targets.clear() }
}

let instances: RecordingResizeObserver[] = []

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

function pointerEvent(type: string, init: { pointerId: number; clientX: number; clientY: number; button?: number }): Event {
  const event = new MouseEvent(type, { clientX: init.clientX, clientY: init.clientY, button: init.button ?? 0, bubbles: true, cancelable: true })
  Object.defineProperty(event, 'pointerId', { value: init.pointerId })
  return event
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

describe('useReviewCanvasViewport', () => {
  it('reports an empty visible rect before the first ResizeObserver measurement', () => {
    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 3000 }))
    viewport.attach(makeCanvasElement())
    expect(viewport.visibleRect.value.width).toBe(0)
    expect(viewport.visibleRect.value.height).toBe(0)
  })

  it('anchors zoom at the pointer so the layout point under the cursor does not move', () => {
    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 3000 }))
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
    const viewport = useReviewCanvasViewport(() => ({ width: 1000, height: 1000 }))
    viewport.setZoom(100)
    expect(viewport.zoom.value).toBe(REVIEW_CANVAS_ZOOM_MAX)
    viewport.setZoom(-5)
    expect(viewport.zoom.value).toBe(REVIEW_CANVAS_ZOOM_MIN)
  })

  it('coalesces N pointermove events into one reactive commit per frame', () => {
    const POINTERMOVE_COUNT = 20
    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 800, 600)
    let writes = 0
    watch(viewport.offset, () => { writes += 1 })
    element.dispatchEvent(pointerEvent('pointerdown', { pointerId: 1, clientX: 0, clientY: 0 }))
    for (let index = 1; index <= POINTERMOVE_COUNT; index += 1) {
      element.dispatchEvent(pointerEvent('pointermove', { pointerId: 1, clientX: index * 10, clientY: 0 }))
    }
    expect(writes).toBe(0)
    flushFrames()
    expect(writes).toBe(1)
  })

  it('fits the whole layout bounding box with padding', () => {
    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 2000 }))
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

  it('scrolls an in-card diff to its end before the canvas begins panning', () => {
    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    const diff = document.createElement('div')
    diff.className = 'diff-viewport'
    Object.defineProperty(diff, 'scrollTop', { value: 0, writable: true })
    Object.defineProperty(diff, 'scrollHeight', { value: 400, writable: true })
    Object.defineProperty(diff, 'clientHeight', { value: 200, writable: true })
    element.appendChild(diff)
    const before = { ...viewport.offset.value }

    const midScroll = wheelEvent({ deltaY: 40 })
    diff.dispatchEvent(midScroll)
    expect(viewport.offset.value).toEqual(before)
    expect(midScroll.defaultPrevented).toBe(false)

    Object.defineProperty(diff, 'scrollTop', { value: 200, writable: true })
    const atScrollEnd = wheelEvent({ deltaY: 40 })
    diff.dispatchEvent(atScrollEnd)
    expect(viewport.offset.value.y).not.toBe(before.y)
    expect(atScrollEnd.defaultPrevented).toBe(true)
  })

  it('starts a pan only from canvas background or card chrome, never from diff text or interactive controls', () => {
    expect(isReviewCanvasPanStart(null)).toBe(false)
    expect(isReviewCanvasPanStart(document.createElement('div'))).toBe(true)
    expect(isReviewCanvasPanStart(document.createElement('button'))).toBe(false)
    const diffLine = document.createElement('div')
    diffLine.className = 'diff-line'
    expect(isReviewCanvasPanStart(diffLine)).toBe(false)

    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 3000 }))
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
    expect(reviewCanvasRectIntersects(base, { left: 50, top: 50, width: 100, height: 100 })).toBe(true)
    expect(reviewCanvasRectIntersects(base, { left: 100, top: 100, width: 100, height: 100 })).toBe(false)
    expect(reviewCanvasRectIntersects(base, { left: 200, top: 200, width: 10, height: 10 })).toBe(false)
  })

  it('clamps offset so the content can never be panned entirely off-screen', () => {
    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    viewport.panBy(-1_000_000, -1_000_000)
    expect(viewport.offset.value.x).toBeGreaterThan(-4000)
    expect(viewport.offset.value.x + 4000 * viewport.zoom.value).toBeGreaterThanOrEqual(REVIEW_CANVAS_FIT_PADDING_PX)
    expect(viewport.offset.value.y + 3000 * viewport.zoom.value).toBeGreaterThanOrEqual(REVIEW_CANVAS_FIT_PADDING_PX)
  })

  it('does not move the viewport when the target is already fully visible', () => {
    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    const before = { ...viewport.offset.value }
    viewport.centerOn({ left: 10, top: 10, width: 20, height: 20 }, false)
    expect(viewport.offset.value).toEqual(before)
  })

  it('centers instantly when prefers-reduced-motion is active', () => {
    vi.stubGlobal('matchMedia', vi.fn().mockReturnValue({ matches: true }))
    const viewport = useReviewCanvasViewport(() => ({ width: 4000, height: 3000 }))
    const element = makeCanvasElement()
    viewport.attach(element)
    resize(element, 1000, 800)
    viewport.centerOn({ left: 3000, top: 2000, width: 100, height: 100 }, true)
    expect(frames.size).toBe(0)
    expect(viewport.offset.value.x).not.toBe(0)
  })
})
