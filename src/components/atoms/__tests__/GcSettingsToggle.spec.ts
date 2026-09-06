import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'

describe('GcSettingsToggle', () => {
  it('emits the native switch value when toggled', async () => {
    const wrapper = mount(GcSettingsToggle, { props: { id: 'test-setting', checked: false } })
    await wrapper.get('input').setValue(true)
    expect(wrapper.emitted('change')).toEqual([[true]])
    wrapper.unmount()
  })

  it('reflects a reverted persisted value and exposes a disabled native control', async () => {
    const wrapper = mount(GcSettingsToggle, { props: { id: 'test-setting', checked: true } })
    await wrapper.setProps({ checked: false, disabled: true })
    expect(wrapper.get('input').element.checked).toBe(false)
    expect(wrapper.get('input').element.disabled).toBe(true)
    expect(wrapper.get('input').attributes('role')).toBe('switch')
    wrapper.unmount()
  })
})
