import { h } from 'vue'
import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'

const options = [{ value: 'comfortable', label: 'Comfortable' }, { value: 'compact', label: 'Compact' }] as const

describe('Settings control molecules', () => {
  it('changes segmented values without submitting an enclosing form and exposes selection', async () => {
    const wrapper = mount(GcSegmentedControl, { props: { modelValue: 'comfortable', label: 'Density', options } })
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

  it('connects description and hint to the control and removes stale references', async () => {
    const wrapper = mount(GcSettingsRow, {
      props: { label: 'Parent', description: 'Absolute path', hint: 'Required path' },
      slots: { default: () => h(GcTextInput, { label: 'Parent' }) },
    })
    const paragraphs = wrapper.findAll('p')
    expect(paragraphs).toHaveLength(2)
    const ids = paragraphs.map(paragraph => paragraph.attributes('id'))
    expect(ids.every(id => id !== undefined && id.length > 0)).toBe(true)
    expect(new Set(ids).size).toBe(ids.length)
    expect(wrapper.get('input').attributes('aria-describedby')).toBe(ids.join(' '))

    await wrapper.setProps({ description: undefined })
    expect(wrapper.get('input').attributes('aria-describedby')).toBe(wrapper.get('p').attributes('id'))

    await wrapper.setProps({ hint: undefined })
    expect(wrapper.get('input').attributes('aria-describedby')).toBeUndefined()
  })

  it.each(['group', 'radiogroup'] as const)('connects a row description to every segmented %s button', async selectionRole => {
    const wrapper = mount(GcSettingsRow, {
      props: { label: 'Density', description: 'Choose a layout' },
      slots: { default: () => h(GcSegmentedControl, { label: 'Density', modelValue: 'comfortable', options, selectionRole }) },
    })
    const descriptionId = wrapper.get('p').attributes('id')
    expect(descriptionId).toBeTruthy()
    const buttons = wrapper.findAll('.gc-segmented-control button')
    expect(buttons).toHaveLength(options.length)
    for (const button of buttons) expect(button.attributes('aria-describedby')).toBe(descriptionId)
    expect(wrapper.get('.gc-segmented-control').attributes('aria-describedby')).toBeUndefined()

    await wrapper.setProps({ description: undefined })
    for (const button of buttons) expect(button.attributes('aria-describedby')).toBeUndefined()
  })

  it('connects a row description to every segmented native radio', () => {
    const wrapper = mount(GcSettingsRow, {
      props: { label: 'Density', description: 'Choose a layout' },
      slots: { default: () => h(GcSegmentedControl, { label: 'Density', modelValue: 'comfortable', options, selectionRole: 'radiogroup', nativeRadio: true }) },
    })
    const descriptionId = wrapper.get('p').attributes('id')
    expect(descriptionId).toBeTruthy()
    const radios = wrapper.findAll('input[type="radio"]')
    expect(radios).toHaveLength(options.length)
    for (const radio of radios) expect(radio.attributes('aria-describedby')).toBe(descriptionId)
  })
})
