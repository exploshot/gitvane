import { ref } from 'vue'

import {
  NO_TAB_INDEX,
  TAB_DRAG_CENTER_DIVISOR,
  TAB_DRAG_OFFSET_ORIGIN,
  TAB_DRAG_THRESHOLD_PX,
  TAB_MOVE_INDEX_OFFSET,
  TAB_MOVE_INSERT_DELETE_COUNT,
  TAB_MOVE_MIN_INDEX,
} from '@/constants/workspace'
import type { TabId } from '@/stores/workspace'

const SINGLE_ID_REMOVAL = 1

export interface TabDragRect {
  id: TabId
  left: number
  width: number
}

export interface TabDragDrop {
  id: TabId
  toIndex: number
}

export function hasCrossedDragThreshold(originX: number, originY: number, currentX: number, currentY: number): boolean {
  return Math.abs(currentX - originX) >= TAB_DRAG_THRESHOLD_PX || Math.abs(currentY - originY) >= TAB_DRAG_THRESHOLD_PX
}

export function indexForPointerX(rects: TabDragRect[], draggedId: TabId, pointerCenterX: number): number {
  const others = rects.filter((rect) => rect.id !== draggedId)
  let index = TAB_MOVE_MIN_INDEX
  for (const rect of others) {
    const midpoint = rect.left + rect.width / TAB_DRAG_CENTER_DIVISOR
    if (pointerCenterX > midpoint) index += TAB_MOVE_INDEX_OFFSET
  }
  return index
}

export function reorderTabIds(order: TabId[], id: TabId, toIndex: number): TabId[] {
  const fromIndex = order.indexOf(id)
  if (fromIndex === NO_TAB_INDEX) return order
  const clampedIndex = Math.min(Math.max(toIndex, TAB_MOVE_MIN_INDEX), order.length - TAB_MOVE_INDEX_OFFSET)
  if (clampedIndex === fromIndex) return order
  const next = order.slice()
  const [moved] = next.splice(fromIndex, SINGLE_ID_REMOVAL)
  if (moved === undefined) return order
  next.splice(clampedIndex, TAB_MOVE_INSERT_DELETE_COUNT, moved)
  return next
}

export function useWorkspaceTabDrag() {
  const draggingId = ref<TabId | null>(null)
  const dragActive = ref(false)
  const offsetX = ref(TAB_DRAG_OFFSET_ORIGIN)
  const order = ref<TabId[]>([])

  let originX = TAB_DRAG_OFFSET_ORIGIN
  let originY = TAB_DRAG_OFFSET_ORIGIN
  let originRects: TabDragRect[] = []
  let originOrder: TabId[] = []
  let tabGap = TAB_DRAG_OFFSET_ORIGIN

  function begin(id: TabId, clientX: number, clientY: number, rects: TabDragRect[], baseOrder: TabId[]): void {
    if (!rects.some((rect) => rect.id === id)) return
    draggingId.value = id
    dragActive.value = false
    offsetX.value = TAB_DRAG_OFFSET_ORIGIN
    originX = clientX
    originY = clientY
    originRects = rects
    originOrder = baseOrder.slice()
    const firstRect = rects[TAB_MOVE_MIN_INDEX]
    const secondRect = rects[TAB_MOVE_INDEX_OFFSET]
    tabGap = firstRect !== undefined && secondRect !== undefined
      ? secondRect.left - firstRect.left - firstRect.width
      : TAB_DRAG_OFFSET_ORIGIN
    order.value = baseOrder.slice()
  }

  function move(clientX: number, clientY: number): void {
    if (draggingId.value === null) return
    if (!dragActive.value) {
      if (!hasCrossedDragThreshold(originX, originY, clientX, clientY)) return
      dragActive.value = true
    }
    const draggedRect = originRects.find((rect) => rect.id === draggingId.value)
    const firstRect = originRects[TAB_MOVE_MIN_INDEX]
    const lastRect = originRects[originRects.length - TAB_MOVE_INDEX_OFFSET]
    if (draggedRect === undefined || firstRect === undefined || lastRect === undefined) return
    const pointerDeltaX = clientX - originX
    offsetX.value = Math.min(
      Math.max(pointerDeltaX, firstRect.left - draggedRect.left),
      lastRect.left + lastRect.width - draggedRect.left - draggedRect.width,
    )
    const pointerCenterX = draggedRect.left + pointerDeltaX + draggedRect.width / TAB_DRAG_CENTER_DIVISOR
    const targetIndex = indexForPointerX(originRects, draggingId.value, pointerCenterX)
    order.value = reorderTabIds(originOrder, draggingId.value, targetIndex)
  }

  function displacementFor(id: TabId): number {
    if (!dragActive.value) return TAB_DRAG_OFFSET_ORIGIN
    if (id === draggingId.value) return offsetX.value
    const firstRect = originRects[TAB_MOVE_MIN_INDEX]
    const original = originRects.find((rect) => rect.id === id)
    if (firstRect === undefined || original === undefined) return TAB_DRAG_OFFSET_ORIGIN
    let left = firstRect.left
    for (const tabId of order.value) {
      if (tabId === id) return left - original.left
      const rect = originRects.find((candidate) => candidate.id === tabId)
      if (rect !== undefined) left += rect.width + tabGap
    }
    return TAB_DRAG_OFFSET_ORIGIN
  }

  function cancel(): void {
    draggingId.value = null
    dragActive.value = false
    offsetX.value = TAB_DRAG_OFFSET_ORIGIN
    order.value = []
    originRects = []
    originOrder = []
    tabGap = TAB_DRAG_OFFSET_ORIGIN
  }

  function end(): TabDragDrop | null {
    const id = draggingId.value
    const wasActive = dragActive.value
    const finalOrder = order.value
    cancel()
    if (id === null || !wasActive) return null
    const toIndex = finalOrder.indexOf(id)
    return toIndex === NO_TAB_INDEX ? null : { id, toIndex }
  }

  return { draggingId, dragActive, offsetX, order, begin, move, displacementFor, end, cancel }
}
