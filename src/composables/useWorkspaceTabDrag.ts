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

  function begin(id: TabId, clientX: number, clientY: number, rects: TabDragRect[], baseOrder: TabId[]): void {
    draggingId.value = id
    dragActive.value = false
    offsetX.value = TAB_DRAG_OFFSET_ORIGIN
    originX = clientX
    originY = clientY
    originRects = rects
    order.value = baseOrder.slice()
  }

  function move(clientX: number, clientY: number): void {
    if (draggingId.value === null) return
    if (!dragActive.value) {
      if (!hasCrossedDragThreshold(originX, originY, clientX, clientY)) return
      dragActive.value = true
    }
    offsetX.value = clientX - originX
    const draggedRect = originRects.find((rect) => rect.id === draggingId.value)
    if (draggedRect === undefined) return
    const pointerCenterX = draggedRect.left + offsetX.value + draggedRect.width / TAB_DRAG_CENTER_DIVISOR
    const targetIndex = indexForPointerX(originRects, draggingId.value, pointerCenterX)
    order.value = reorderTabIds(order.value, draggingId.value, targetIndex)
  }

  function end(): TabDragDrop | null {
    const id = draggingId.value
    const wasActive = dragActive.value
    const finalOrder = order.value
    draggingId.value = null
    dragActive.value = false
    offsetX.value = TAB_DRAG_OFFSET_ORIGIN
    order.value = []
    originRects = []
    if (id === null || !wasActive) return null
    const toIndex = finalOrder.indexOf(id)
    return toIndex === NO_TAB_INDEX ? null : { id, toIndex }
  }

  return { draggingId, dragActive, offsetX, order, begin, move, end }
}
