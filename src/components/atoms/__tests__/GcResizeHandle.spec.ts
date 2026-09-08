import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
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
  it('inverts the bottom pane direction', async () => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 300, min: 140, max: 640, label: 'Diff', axis: 'y', direction: -1 } })
    await wrapper.trigger('keydown', { key: 'ArrowUp' })
    expect(wrapper.emitted('update:modelValue')).toEqual([[312]])
    wrapper.unmount()
  })
})
