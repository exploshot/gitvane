import { computed, onScopeDispose, ref } from 'vue'
import type { ComputedRef, Ref } from 'vue'

import { DIFF_VIEWPORT } from '@/constants/diffViewport'
import { CANVAS_KEYBOARD } from '@/constants/canvas'
import { interfaceCoordinateScale } from '@/composables/interfaceScale'
import {
  REVIEW_CANVAS_CARD_SELECTOR,
  REVIEW_CANVAS_CENTER_MOTION_MS,
  REVIEW_CANVAS_DRAG_THRESHOLD_PX,
  REVIEW_CANVAS_FIT_PADDING_PX,
  REVIEW_CANVAS_PAN_BLOCKED_SELECTOR,
  REVIEW_CANVAS_PAN_WHEEL_FACTOR,
  REVIEW_CANVAS_SCROLL_EDGE_TOLERANCE_PX,
  REVIEW_CANVAS_SCROLLABLE_SELECTOR,
  REVIEW_CANVAS_ZOOM_MAX,
  REVIEW_CANVAS_ZOOM_MIN,
  REVIEW_CANVAS_ZOOM_STEP,
} from '@/constants/reviewCanvas'

const WHEEL_DELTA_MODE_LINE = 1
const WHEEL_DELTA_MODE_PAGE = 2
const REDUCED_MOTION_QUERY = '(prefers-reduced-motion: reduce)'
const PANNABLE_POINTER_BUTTONS: readonly number[] = [0, 1]

export interface CanvasPoint { x: number; y: number }
export interface CanvasRect { top: number; left: number; width: number; height: number }
export interface CanvasContentSize { width: number; height: number }
export interface CanvasFitInsets { left: number; right: number; top: number; bottom: number }
export interface CanvasFit { zoom: number; offset: CanvasPoint }

export function calculateCanvasFit(
  content: CanvasContentSize | CanvasRect, host: CanvasContentSize, insets: CanvasFitInsets,
  minimumZoom = Number.EPSILON, maximumZoom = REVIEW_CANVAS_ZOOM_MAX, anchorX?: number,
): CanvasFit {
  if (host.width <= 0 || host.height <= 0 || content.width <= 0 || content.height <= 0) {
    return { zoom: 1, offset: { x: 0, y: 0 } }
  }
  const width = Math.max(0, host.width - insets.left - insets.right)
  const height = Math.max(0, host.height - insets.top - insets.bottom)
  const naturalZoom = Math.min(width / content.width, height / content.height) * (1 - Number.EPSILON)
  const zoom = Math.min(maximumZoom, Math.max(minimumZoom, naturalZoom))
  const left = 'left' in content ? content.left : 0
  const top = 'top' in content ? content.top : 0
  return { zoom, offset: {
    x: naturalZoom < minimumZoom ? insets.left - (anchorX ?? left) * zoom
      : insets.left + (width - content.width * zoom) / 2 - left * zoom,
    y: naturalZoom < minimumZoom && content.height * zoom > height
      ? insets.top - top * zoom
      : insets.top + (height - content.height * zoom) / 2 - top * zoom,
  } }
}

export interface CanvasViewport {
  offset: Readonly<Ref<CanvasPoint>>
  zoom: Readonly<Ref<number>>
  interactionRevision: Readonly<Ref<number>>
  isPanning: Readonly<Ref<boolean>>
  hostSize: ComputedRef<CanvasContentSize>
  visibleRect: ComputedRef<CanvasRect>
  panBy(dx: number, dy: number): void
  zoomAt(factor: number, clientX: number, clientY: number): void
  setZoom(value: number): void
  fitToView(minimumZoom?: number): void
  centerOn(target: CanvasRect, animate: boolean, force?: boolean, insets?: CanvasFitInsets): void
  setKeyboardEnabled(enabled: boolean): void
  attach(element: HTMLElement): void
  detach(): void
}

export function isCanvasPanStart(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false
  return target.closest(REVIEW_CANVAS_PAN_BLOCKED_SELECTOR) === null
}

export function canvasRectIntersects(a: CanvasRect, b: CanvasRect): boolean {
  return a.left < b.left + b.width && a.left + a.width > b.left && a.top < b.top + b.height && a.top + a.height > b.top
}

export function canvasRectContains(outer: CanvasRect, inner: CanvasRect, insets: CanvasFitInsets, zoomValue: number): boolean {
  return inner.left >= outer.left + insets.left / zoomValue
    && inner.top >= outer.top + insets.top / zoomValue
    && inner.left + inner.width <= outer.left + outer.width - insets.right / zoomValue
    && inner.top + inner.height <= outer.top + outer.height - insets.bottom / zoomValue
}

function prefersReducedMotionActive(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false
  return window.matchMedia(REDUCED_MOTION_QUERY).matches
}

function clampZoom(value: number, minimum = REVIEW_CANVAS_ZOOM_MIN): number {
  return Math.min(REVIEW_CANVAS_ZOOM_MAX, Math.max(minimum, value))
}

function clampAxis(value: number, scaledContentSize: number, viewportSize: number, maximum = 0): number {
  if (scaledContentSize <= viewportSize) return (viewportSize - scaledContentSize) / 2
  return Math.min(maximum, Math.max(viewportSize - scaledContentSize, value))
}

function enclosingCard(target: EventTarget | null): HTMLElement | null {
  if (!(target instanceof Element)) return null
  return target.closest<HTMLElement>(REVIEW_CANVAS_CARD_SELECTOR)
}

function axisConsumesWheel(offset: number, extent: number, total: number, delta: number): boolean {
  if (delta < 0) return offset > REVIEW_CANVAS_SCROLL_EDGE_TOLERANCE_PX
  if (delta > 0) return offset + extent < total - REVIEW_CANVAS_SCROLL_EDGE_TOLERANCE_PX
  return false
}

function wheelConsumedByScrollable(element: HTMLElement, event: WheelEvent): boolean {
  return axisConsumesWheel(element.scrollTop, element.clientHeight, element.scrollHeight, event.deltaY)
    || axisConsumesWheel(element.scrollLeft, element.clientWidth, element.scrollWidth, event.deltaX)
}

function wheelScrollsInsideCard(event: WheelEvent, card: HTMLElement): boolean {
  let element = event.target instanceof Element ? event.target : null
  while (element !== null && card.contains(element)) {
    const scrollable = element.closest<HTMLElement>(REVIEW_CANVAS_SCROLLABLE_SELECTOR)
    if (scrollable === null || !card.contains(scrollable)) return false
    if (wheelConsumedByScrollable(scrollable, event)) return true
    element = scrollable.parentElement
  }
  return false
}

function wheelDelta(event: WheelEvent, width: number, height: number): CanvasPoint {
  if (event.deltaMode === WHEEL_DELTA_MODE_PAGE) {
    return { x: event.deltaX * width, y: event.deltaY * height }
  }
  const scale = event.deltaMode === WHEEL_DELTA_MODE_LINE ? DIFF_VIEWPORT.rowHeight : REVIEW_CANVAS_PAN_WHEEL_FACTOR
  return { x: event.deltaX * scale, y: event.deltaY * scale }
}

function easeOutCubic(t: number): number {
  return 1 - Math.pow(1 - t, 3)
}

function now(): number {
  return typeof performance !== 'undefined' ? performance.now() : Date.now()
}

export function useCanvasViewport(contentSize: () => CanvasContentSize, canPanStart: (event: PointerEvent) => boolean = () => true,
  minimumFitZoom = Number.EPSILON, fitInsets: () => CanvasFitInsets = () => ({
    left: REVIEW_CANVAS_FIT_PADDING_PX, right: REVIEW_CANVAS_FIT_PADDING_PX,
    top: REVIEW_CANVAS_FIT_PADDING_PX, bottom: REVIEW_CANVAS_FIT_PADDING_PX,
  }), fitBounds: () => CanvasContentSize | CanvasRect = contentSize,
  shouldClampOnResize: () => boolean = () => true,
  fitAnchorX: () => number | undefined = () => undefined): CanvasViewport {
  const offset = ref<CanvasPoint>({ x: 0, y: 0 })
  const zoom = ref(1)
  const isPanning = ref(false)
  const interactionRevision = ref(0)
  const elementWidth = ref(0)
  const elementHeight = ref(0)

  let attachedElement: HTMLElement | null = null
  let resizeObserver: ResizeObserver | null = null
  let interactionGeneration = 0

  let activePointerId: number | null = null
  let dragOrigin: CanvasPoint | null = null
  let dragStartOffset: CanvasPoint | null = null
  let dragFrame: number | null = null
  let dragPendingOffset: CanvasPoint | null = null

  let centerFrame: number | null = null
  let keyboardEnabled = true

  function setKeyboardEnabled(enabled: boolean): void {
    keyboardEnabled = enabled
  }

  function markInteraction(): void {
    interactionGeneration += 1
    interactionRevision.value += 1
  }

  function clampOffset(point: CanvasPoint, zoomValue: number = zoom.value): CanvasPoint {
    const size = contentSize()
    const anchorX = fitAnchorX()
    return {
      x: clampAxis(point.x, size.width * zoomValue, elementWidth.value,
        anchorX === undefined ? 0 : fitInsets().left - anchorX * zoomValue),
      y: clampAxis(point.y, size.height * zoomValue, elementHeight.value),
    }
  }

  const visibleRect = computed<CanvasRect>(() => ({
    left: -offset.value.x / zoom.value,
    top: -offset.value.y / zoom.value,
    width: elementWidth.value / zoom.value,
    height: elementHeight.value / zoom.value,
  }))
  const hostSize = computed<CanvasContentSize>(() => ({ width: elementWidth.value, height: elementHeight.value }))

  function panBy(dx: number, dy: number): void {
    markInteraction()
    offset.value = clampOffset({ x: offset.value.x + dx, y: offset.value.y + dy })
  }

  function setZoom(value: number): void {
    markInteraction()
    const nextZoom = clampZoom(value, Math.max(minimumFitZoom, REVIEW_CANVAS_ZOOM_MIN))
    zoom.value = nextZoom
    offset.value = clampOffset(offset.value, nextZoom)
  }

  function fittedZoom(): number {
    return calculateCanvasFit(fitBounds(), hostSize.value, fitInsets(), minimumFitZoom).zoom
  }

  function zoomAt(factor: number, clientX: number, clientY: number): void {
    markInteraction()
    const rect = attachedElement?.getBoundingClientRect() ?? { left: 0, top: 0 }
    const screenX = (clientX - rect.left) / interfaceCoordinateScale()
    const screenY = (clientY - rect.top) / interfaceCoordinateScale()
    const currentZoom = zoom.value
    const requestedZoom = currentZoom * factor
    const crossesNativeZoom = (currentZoom < 1 && requestedZoom > 1) || (currentZoom > 1 && requestedZoom < 1)
    const nextZoom = clampZoom(crossesNativeZoom ? 1 : requestedZoom,
      Math.min(zoom.value, Math.max(minimumFitZoom, Math.min(fittedZoom(), REVIEW_CANVAS_ZOOM_MIN))))
    const layoutX = (screenX - offset.value.x) / currentZoom
    const layoutY = (screenY - offset.value.y) / currentZoom
    zoom.value = nextZoom
    offset.value = clampOffset({ x: screenX - layoutX * nextZoom, y: screenY - layoutY * nextZoom }, nextZoom)
  }

  function fitToView(minimumZoom = minimumFitZoom): void {
    markInteraction()
    const fit = calculateCanvasFit(fitBounds(), hostSize.value, fitInsets(), minimumZoom,
      REVIEW_CANVAS_ZOOM_MAX, fitAnchorX())
    zoom.value = fit.zoom
    offset.value = fit.offset
  }

  function cancelCenterAnimation(): void {
    if (centerFrame !== null && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(centerFrame)
    centerFrame = null
  }

  function centerOn(target: CanvasRect, animate: boolean, force = false, insets: CanvasFitInsets = {
    left: 0, right: 0, top: 0, bottom: 0,
  }): void {
    const availableWidth = Math.max(0, elementWidth.value - insets.left - insets.right)
    const availableHeight = Math.max(0, elementHeight.value - insets.top - insets.bottom)
    const requiredZoom = Math.min(
      target.width > 0 ? availableWidth / target.width : zoom.value,
      target.height > 0 ? availableHeight / target.height : zoom.value,
    )
    const nextZoom = Math.max(minimumFitZoom, Math.min(zoom.value, requiredZoom))
    if (!force && nextZoom === zoom.value && canvasRectContains(visibleRect.value, target, insets, zoom.value)) return
    const centerX = target.left + target.width / 2
    const centerY = target.top + target.height / 2
    const targetOffset = {
      x: insets.left + availableWidth / 2 - centerX * nextZoom,
      y: insets.top + availableHeight / 2 - centerY * nextZoom,
    }
    const desired = insets.left + insets.right + insets.top + insets.bottom > 0
      ? targetOffset : clampOffset(targetOffset, nextZoom)
    cancelCenterAnimation()
    markInteraction()
    zoom.value = nextZoom
    const generation = interactionGeneration
    if (!animate || prefersReducedMotionActive()) {
      offset.value = desired
      return
    }
    const start = { ...offset.value }
    const startTime = now()
    const step = (): void => {
      if (generation !== interactionGeneration) return
      const elapsed = now() - startTime
      const t = Math.min(1, elapsed / REVIEW_CANVAS_CENTER_MOTION_MS)
      const eased = easeOutCubic(t)
      offset.value = { x: start.x + (desired.x - start.x) * eased, y: start.y + (desired.y - start.y) * eased }
      if (t < 1) centerFrame = requestAnimationFrame(step)
      else centerFrame = null
    }
    centerFrame = requestAnimationFrame(step)
  }

  function scheduleDragCommit(): void {
    if (dragFrame !== null) return
    dragFrame = requestAnimationFrame(() => {
      dragFrame = null
      if (dragPendingOffset !== null) {
        offset.value = clampOffset(dragPendingOffset)
        dragPendingOffset = null
      }
    })
  }

  function onPointerDown(event: PointerEvent): void {
    if (!PANNABLE_POINTER_BUTTONS.includes(event.button) || !canPanStart(event)) return
    if (!isCanvasPanStart(event.target)) return
    activePointerId = event.pointerId
    dragOrigin = { x: event.clientX, y: event.clientY }
    dragStartOffset = { ...offset.value }
    cancelCenterAnimation()
    if (event.currentTarget instanceof HTMLElement && typeof event.currentTarget.setPointerCapture === 'function') {
      event.currentTarget.setPointerCapture(event.pointerId)
    }
  }

  function onPointerMove(event: PointerEvent): void {
    if (activePointerId === null || event.pointerId !== activePointerId || dragOrigin === null || dragStartOffset === null) return
    const dx = (event.clientX - dragOrigin.x) / interfaceCoordinateScale()
    const dy = (event.clientY - dragOrigin.y) / interfaceCoordinateScale()
    if (!isPanning.value && Math.hypot(dx, dy) < REVIEW_CANVAS_DRAG_THRESHOLD_PX) return
    isPanning.value = true
    markInteraction()
    dragPendingOffset = { x: dragStartOffset.x + dx, y: dragStartOffset.y + dy }
    scheduleDragCommit()
  }

  function endDrag(event: PointerEvent): void {
    if (activePointerId === null || event.pointerId !== activePointerId) return
    activePointerId = null
    dragOrigin = null
    dragStartOffset = null
    isPanning.value = false
    if (dragFrame !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(dragFrame)
      dragFrame = null
    }
    if (dragPendingOffset !== null) {
      offset.value = clampOffset(dragPendingOffset)
      dragPendingOffset = null
    }
  }

  function onWheel(event: WheelEvent): void {
    if (event.ctrlKey || event.metaKey) {
      event.preventDefault()
      const factor = event.deltaY < 0 ? REVIEW_CANVAS_ZOOM_STEP : 1 / REVIEW_CANVAS_ZOOM_STEP
      zoomAt(factor, event.clientX, event.clientY)
      return
    }
    const card = enclosingCard(event.target)
    if (card !== null && wheelScrollsInsideCard(event, card)) return
    event.preventDefault()
    if (card !== null) return
    const delta = wheelDelta(event, elementWidth.value, elementHeight.value)
    panBy(-delta.x, -delta.y)
  }

  function onKeydown(event: KeyboardEvent): void {
    if (!keyboardEnabled || event.target !== attachedElement || event.altKey || event.ctrlKey || event.metaKey) return
    const center = attachedElement?.getBoundingClientRect()
    if (event.key === 'ArrowLeft') panBy(CANVAS_KEYBOARD.panStep, 0)
    else if (event.key === 'ArrowRight') panBy(-CANVAS_KEYBOARD.panStep, 0)
    else if (event.key === 'ArrowUp') panBy(0, CANVAS_KEYBOARD.panStep)
    else if (event.key === 'ArrowDown') panBy(0, -CANVAS_KEYBOARD.panStep)
    else if (event.key === CANVAS_KEYBOARD.fitKey) fitToView()
    else if (center && (event.key === '+' || event.key === '=')) zoomAt(CANVAS_KEYBOARD.zoomFactor, center.left + center.width / 2, center.top + center.height / 2)
    else if (center && event.key === '-') zoomAt(1 / CANVAS_KEYBOARD.zoomFactor, center.left + center.width / 2, center.top + center.height / 2)
    else return
    event.preventDefault()
  }

  function attach(element: HTMLElement): void {
    detach()
    attachedElement = element
    const bounds = element.getBoundingClientRect()
    elementWidth.value = bounds.width / interfaceCoordinateScale()
    elementHeight.value = bounds.height / interfaceCoordinateScale()
    if (typeof ResizeObserver === 'function') {
      resizeObserver = new ResizeObserver((entries) => {
        const entry = entries[0]
        if (entry === undefined) return
        cancelCenterAnimation()
        elementWidth.value = entry.contentRect.width
        elementHeight.value = entry.contentRect.height
        if (shouldClampOnResize()) offset.value = clampOffset(offset.value)
      })
      resizeObserver.observe(element)
    }
    element.addEventListener('pointerdown', onPointerDown)
    element.addEventListener('pointermove', onPointerMove)
    element.addEventListener('pointerup', endDrag)
    element.addEventListener('pointercancel', endDrag)
    element.addEventListener('lostpointercapture', endDrag as EventListener)
    element.addEventListener('wheel', onWheel, { passive: false })
    element.addEventListener('keydown', onKeydown)
  }

  function detach(): void {
    resizeObserver?.disconnect()
    resizeObserver = null
    if (attachedElement !== null) {
      attachedElement.removeEventListener('pointerdown', onPointerDown)
      attachedElement.removeEventListener('pointermove', onPointerMove)
      attachedElement.removeEventListener('pointerup', endDrag)
      attachedElement.removeEventListener('pointercancel', endDrag)
      attachedElement.removeEventListener('lostpointercapture', endDrag as EventListener)
      attachedElement.removeEventListener('wheel', onWheel)
      attachedElement.removeEventListener('keydown', onKeydown)
    }
    attachedElement = null
    elementWidth.value = 0
    elementHeight.value = 0
    activePointerId = null
    dragOrigin = null
    dragStartOffset = null
    isPanning.value = false
    if (dragFrame !== null && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(dragFrame)
    dragFrame = null
    dragPendingOffset = null
    cancelCenterAnimation()
  }

  onScopeDispose(detach)

  return { offset, zoom, interactionRevision, isPanning, hostSize, visibleRect, panBy, zoomAt, setZoom, fitToView, centerOn, setKeyboardEnabled, attach, detach }
}
