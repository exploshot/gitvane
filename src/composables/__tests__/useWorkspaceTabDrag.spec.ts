import { describe, expect, it } from 'vitest'

import {
  hasCrossedDragThreshold,
  indexForPointerX,
  reorderTabIds,
  useWorkspaceTabDrag,
} from '@/composables/useWorkspaceTabDrag'
import type { TabDragRect } from '@/composables/useWorkspaceTabDrag'
import { TAB_DRAG_THRESHOLD_PX } from '@/constants/workspace'
import type { TabId } from '@/stores/workspace'

const FIRST: TabId = 'tab-1'
const SECOND: TabId = 'tab-2'
const THIRD: TabId = 'tab-3'
const ABSENT: TabId = 'tab-absent'

const RECTS: TabDragRect[] = [
  { id: FIRST, left: 0, width: 100 },
  { id: SECOND, left: 100, width: 100 },
  { id: THIRD, left: 200, width: 100 },
]

describe('hasCrossedDragThreshold', () => {
  it('stays false under the threshold on both axes', () => {
    expect(hasCrossedDragThreshold(0, 0, TAB_DRAG_THRESHOLD_PX - 1, 0)).toBe(false)
    expect(hasCrossedDragThreshold(0, 0, 0, TAB_DRAG_THRESHOLD_PX - 1)).toBe(false)
  })

  it('flips true once either axis reaches the threshold', () => {
    expect(hasCrossedDragThreshold(0, 0, TAB_DRAG_THRESHOLD_PX, 0)).toBe(true)
    expect(hasCrossedDragThreshold(0, 0, 0, TAB_DRAG_THRESHOLD_PX)).toBe(true)
    expect(hasCrossedDragThreshold(0, 0, -TAB_DRAG_THRESHOLD_PX, 0)).toBe(true)
  })
})

describe('indexForPointerX', () => {
  it('resolves index 0 when the pointer sits before every other tab midpoint', () => {
    expect(indexForPointerX(RECTS, FIRST, 10)).toBe(0)
  })

  it('resolves the last index when the pointer sits past every other tab midpoint', () => {
    expect(indexForPointerX(RECTS, FIRST, 290)).toBe(2)
  })

  it('resolves a middle index between two midpoints', () => {
    expect(indexForPointerX(RECTS, FIRST, 160)).toBe(1)
  })

  it('excludes the dragged tab itself from the midpoint comparison', () => {
    expect(indexForPointerX(RECTS, SECOND, 10)).toBe(0)
  })
})

describe('reorderTabIds', () => {
  const order = [FIRST, SECOND, THIRD]

  it('moves a tab to a later index', () => {
    expect(reorderTabIds(order, FIRST, 2)).toEqual([SECOND, THIRD, FIRST])
  })

  it('moves a tab to an earlier index', () => {
    expect(reorderTabIds(order, THIRD, 0)).toEqual([THIRD, FIRST, SECOND])
  })

  it('clamps a target index beyond the end', () => {
    expect(reorderTabIds(order, FIRST, 99)).toEqual([SECOND, THIRD, FIRST])
  })

  it('clamps a negative target index', () => {
    expect(reorderTabIds(order, THIRD, -5)).toEqual([THIRD, FIRST, SECOND])
  })

  it('returns the same array reference when the index does not change', () => {
    expect(reorderTabIds(order, SECOND, 1)).toBe(order)
  })

  it('returns the same array reference for an unknown id', () => {
    expect(reorderTabIds(order, ABSENT, 0)).toBe(order)
  })
})

describe('useWorkspaceTabDrag', () => {
  it('does not activate a drag before the pointer crosses the threshold', () => {
    const drag = useWorkspaceTabDrag()
    drag.begin(FIRST, 50, 0, RECTS, [FIRST, SECOND, THIRD])
    drag.move(50 + TAB_DRAG_THRESHOLD_PX - 1, 0)

    expect(drag.dragActive.value).toBe(false)
    expect(drag.order.value).toEqual([FIRST, SECOND, THIRD])
  })

  it('activates and reorders live once the threshold is crossed', () => {
    const drag = useWorkspaceTabDrag()
    drag.begin(FIRST, 50, 0, RECTS, [FIRST, SECOND, THIRD])
    drag.move(50 + 260, 0)

    expect(drag.dragActive.value).toBe(true)
    expect(drag.order.value).toEqual([SECOND, THIRD, FIRST])
    expect(drag.offsetX.value).toBe(RECTS[2]!.left - RECTS[0]!.left)
  })

  it('resolves the drop as the final reordered index and resets state', () => {
    const drag = useWorkspaceTabDrag()
    drag.begin(FIRST, 50, 0, RECTS, [FIRST, SECOND, THIRD])
    drag.move(50 + 260, 0)

    const result = drag.end()

    expect(result).toEqual({ id: FIRST, toIndex: 2 })
    expect(drag.draggingId.value).toBeNull()
    expect(drag.dragActive.value).toBe(false)
    expect(drag.offsetX.value).toBe(0)
    expect(drag.order.value).toEqual([])
  })

  it('returns null on drop when the threshold was never crossed', () => {
    const drag = useWorkspaceTabDrag()
    drag.begin(FIRST, 50, 0, RECTS, [FIRST, SECOND, THIRD])

    expect(drag.end()).toBeNull()
  })
})
