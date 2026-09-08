import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'

describe('pane resizing', () => {
  it('bounds keyboard resizing and exposes the current accessible value', async () => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 220, min: 160, max: 420, label: 'Explorer' } })
    await wrapper.trigger('keydown', { key: 'ArrowRight' })
    await wrapper.trigger('keydown', { key: 'Home' })
    await wrapper.trigger('keydown', { key: 'End' })
    expect(wrapper.emitted('update:modelValue')).toEqual([[232], [160], [420]])
    expect(wrapper.attributes('aria-valuenow')).toBe('220')
    wrapper.unmount()
  })
  it.each([
    { axis: 'x' as const, direction: 1 as const, expected: [222, 420, 160] },
    { axis: 'x' as const, direction: -1 as const, expected: [219, 160, 420] },
    { axis: 'y' as const, direction: -1 as const, expected: [219, 160, 420] },
  ])('emits bounded integer sizes for fractional $axis pointer positions with direction $direction', async ({ axis, direction, expected }) => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 220.4, min: 160, max: 420, label: 'Pane', axis, direction } })
    const capture = vi.fn()
    Object.defineProperty(wrapper.element, 'setPointerCapture', { value: capture })
    await wrapper.trigger('pointerdown', { button: 0, pointerId: 7, clientX: 10.25, clientY: 10.25 })
    expect(capture).toHaveBeenCalledWith(7)
    await wrapper.trigger('pointermove', { pointerId: 8, clientX: 99.5, clientY: 99.5 })
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
    for (const coordinate of [11.5, 10000.75, -10000.75]) {
      await wrapper.trigger('pointermove', { pointerId: 7, clientX: coordinate, clientY: coordinate })
    }
    expect(wrapper.emitted('update:modelValue')).toEqual(expected.map(value => [value]))
    await wrapper.trigger('pointerup', { pointerId: 7 })
    await wrapper.trigger('pointermove', { pointerId: 7, clientX: 40.5, clientY: 40.5 })
    expect(wrapper.emitted('update:modelValue')).toHaveLength(3)
    wrapper.unmount()
  })
  it('inverts the bottom pane direction', async () => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 300, min: 140, max: 640, label: 'Diff', axis: 'y', direction: -1 } })
    await wrapper.trigger('keydown', { key: 'ArrowUp' })
    expect(wrapper.emitted('update:modelValue')).toEqual([[312]])
    wrapper.unmount()
  })
})
