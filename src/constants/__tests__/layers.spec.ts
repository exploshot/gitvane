import { describe, expect, it } from 'vitest'
import { CONTEXT_MENU_GEOMETRY } from '@/constants/contextMenu'
import { DEPENDENCY_POPOVER } from '@/constants/dependencyPopover'
import { GRAPH_REF_MENU_GEOMETRY } from '@/constants/graphRefMenu'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { LAYER } from '@/constants/layers'
import { MODAL_LAYER } from '@/constants/modal'
import { SELECT_GEOMETRY } from '@/constants/select'
import { TOOLTIP_GEOMETRY } from '@/constants/tooltip'

describe('layer scale', () => {
  it('orders popovers, menus, modal, listbox, toast and tooltip strictly', () => {
    const ordered = [
      ISSUE_HOVER.layer,
      DEPENDENCY_POPOVER.layer,
      CONTEXT_MENU_GEOMETRY.layer,
      GRAPH_REF_MENU_GEOMETRY.layer,
      MODAL_LAYER,
      SELECT_GEOMETRY.layer,
      LAYER.toast,
      TOOLTIP_GEOMETRY.layer,
    ]
    expect(ordered).toHaveLength(8)
    expect(ordered).toEqual([...ordered].sort((left, right) => left - right))
    expect(SELECT_GEOMETRY.layer).toBeGreaterThan(MODAL_LAYER)
    expect(LAYER.toast).toBeGreaterThan(SELECT_GEOMETRY.layer)
    expect(TOOLTIP_GEOMETRY.layer).toBeGreaterThan(LAYER.toast)
    expect(new Set(Object.values(LAYER)).size).toBe(Object.keys(LAYER).length)
  })
})
