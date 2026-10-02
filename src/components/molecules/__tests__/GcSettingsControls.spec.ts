import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'

const options = [{ value: 'comfortable', label: 'Comfortable' }, { value: 'compact', label: 'Compact' }] as const

describe('Settings control molecules', () => {
  it('changes segmented values without submitting an enclosing form and exposes selection', async () => {
    const wrapper = mount(GcSettingsSegmented, { props: { modelValue: 'comfortable', label: 'Density', options } })
    const buttons = wrapper.findAll('button')
    expect(buttons).toHaveLength(options.length)
    expect(buttons.length).toBeGreaterThan(0)
    for (const button of buttons) expect(button.attributes('type')).toBe('button')
    expect(buttons[0].attributes('aria-pressed')).toBe('true')
    await buttons[1].trigger('click')
    expect(wrapper.emitted('update:modelValue')).toEqual([['compact']])
    await wrapper.setProps({ modelValue: 'compact', disabled: true })
    expect(buttons[1].attributes('aria-pressed')).toBe('true')
    for (const button of buttons) expect(button.attributes('disabled')).toBeDefined()
  })

  it('associates a settings row label with its control and describes unavailable rows', () => {
    const wrapper = mount(GcSettingsRow, { props: { label: 'Restore', description: 'Previous session', controlId: 'restore', disabled: true }, slots: { default: '<input id="restore" />' } })
    expect(wrapper.get('label').attributes('for')).toBe(wrapper.get('input').attributes('id'))
    expect(wrapper.get('p').text()).toBe('Previous session')
    expect(wrapper.attributes('aria-disabled')).toBe('true')
  })

})
