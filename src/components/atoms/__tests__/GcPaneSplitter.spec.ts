import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import { pointerEvent } from '@/tests/support/pointerEvents'

import GcPaneSplitter from '@/components/atoms/GcPaneSplitter.vue'
import { REVIEW_DETAIL_PANE_SPLITTER_SHIFT_STEP_PX, REVIEW_DETAIL_PANE_SPLITTER_STEP_PX } from '@/constants/reviewDetailPane'

function mountSplitter(width = 480) {
  return mount(GcPaneSplitter, { props: { width, min: 360, max: 960, defaultWidth: 480 } })
}

describe('GcPaneSplitter', () => {
  it('exposes separator semantics with the current value and bounds', () => {
    const wrapper = mountSplitter(500)
    const separator = wrapper.get('[role="separator"]')
    expect(separator.attributes('aria-orientation')).toBe('vertical')
    expect(separator.attributes('aria-valuenow')).toBe('500')
    expect(separator.attributes('aria-valuemin')).toBe('360')
    expect(separator.attributes('aria-valuemax')).toBe('960')
  })

  it('steps the width with arrow keys and jumps to bounds with home/end', async () => {
    const wrapper = mountSplitter(480)
    const separator = wrapper.get('[role="separator"]')

    await separator.trigger('keydown', { key: 'ArrowLeft' })
    expect(wrapper.emitted('update:width')?.[0]).toEqual([480 - REVIEW_DETAIL_PANE_SPLITTER_STEP_PX])

    await separator.trigger('keydown', { key: 'ArrowRight', shiftKey: true })
    expect(wrapper.emitted('update:width')?.[1]).toEqual([480 + REVIEW_DETAIL_PANE_SPLITTER_SHIFT_STEP_PX])

    await separator.trigger('keydown', { key: 'Home' })
    expect(wrapper.emitted('update:width')?.[2]).toEqual([360])

    await separator.trigger('keydown', { key: 'End' })
    expect(wrapper.emitted('update:width')?.[3]).toEqual([960])
  })

  it('resizes from the drag origin so the pane grows as the pointer moves left', async () => {
    const wrapper = mountSplitter(480)
    const separator = wrapper.get('[role="separator"]')
    const element = separator.element as HTMLElement
    element.setPointerCapture = () => undefined

    element.dispatchEvent(pointerEvent('pointerdown', { pointerId: 1, clientY: 0, button: 0, clientX: 1000 }))
    element.dispatchEvent(pointerEvent('pointermove', { pointerId: 1, clientY: 0, clientX: 900 }))
    element.dispatchEvent(pointerEvent('pointermove', { pointerId: 1, clientY: 0, clientX: 700 }))
    element.dispatchEvent(pointerEvent('pointermove', { pointerId: 1, clientY: 0, clientX: 1100 }))
    element.dispatchEvent(pointerEvent('pointerup', { pointerId: 1, clientX: 1100, clientY: 0 }))
    element.dispatchEvent(pointerEvent('pointermove', { pointerId: 1, clientY: 0, clientX: 0 }))

    expect(wrapper.emitted('update:width')).toEqual([[580], [780], [380]])
  })

  it('resets to the default width on double-click and toggles collapse on enter/space', async () => {
    const wrapper = mountSplitter(700)
    const separator = wrapper.get('[role="separator"]')

    await separator.trigger('dblclick')
    expect(wrapper.emitted('update:width')?.[0]).toEqual([480])

    await separator.trigger('keydown', { key: 'Enter' })
    await separator.trigger('keydown', { key: ' ' })
    expect(wrapper.emitted('toggleCollapsed')).toHaveLength(2)
  })

  it('ignores input while disabled', async () => {
    const wrapper = mount(GcPaneSplitter, { props: { width: 480, min: 360, max: 960, defaultWidth: 480, disabled: true } })
    const separator = wrapper.get('[role="separator"]')
    expect(separator.attributes('aria-disabled')).toBe('true')

    await separator.trigger('dblclick')
    await separator.trigger('keydown', { key: 'ArrowLeft' })
    expect(wrapper.emitted('update:width')).toBeUndefined()
  })
})
