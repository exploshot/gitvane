import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcSettingsCheckbox from '@/components/atoms/GcSettingsCheckbox.vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsSelect from '@/components/atoms/GcSettingsSelect.vue'
import GcSettingsSlider from '@/components/atoms/GcSettingsSlider.vue'
import GcSettingsTextInput from '@/components/atoms/GcSettingsTextInput.vue'

const options = [{ value: 'day', label: 'After 24 hours' }, { value: 'week', label: 'After a week' }] as const

describe('Settings control atoms', () => {
  it('labels text input, emits edits, and exposes invalid and disabled states', async () => {
    const wrapper = mount(GcSettingsTextInput, { props: { modelValue: '', label: 'Search settings', type: 'search' } })
    expect(wrapper.attributes('aria-label')).toBe('Search settings')
    expect(wrapper.attributes('type')).toBe('search')
    await wrapper.get('input').setValue('appearance')
    expect(wrapper.emitted('update:modelValue')).toEqual([['appearance']])
    await wrapper.setProps({ disabled: true, invalid: true })
    expect(wrapper.attributes('disabled')).toBeDefined()
    expect(wrapper.attributes('aria-invalid')).toBe('true')
  })

  it('uses native checkbox state for a labelled boolean setting', async () => {
    const wrapper = mount(GcSettingsCheckbox, { props: { modelValue: false, label: 'Amend' } })
    expect(wrapper.attributes('type')).toBe('checkbox')
    expect(wrapper.attributes('aria-label')).toBe('Amend')
    await wrapper.get('input').setValue(true)
    expect(wrapper.emitted('update:modelValue')).toEqual([[true]])
    await wrapper.setProps({ modelValue: true, disabled: true })
    expect((wrapper.element as HTMLInputElement).checked).toBe(true)
    expect((wrapper.element as HTMLInputElement).disabled).toBe(true)
  })

  it('renders the supplied select choices and emits the selected value', async () => {
    const wrapper = mount(GcSettingsSelect, { props: { modelValue: 'day', label: 'Reclaim worktree', options } })
    expect(wrapper.findAll('option')).toHaveLength(options.length)
    expect(wrapper.findAll('option').length).toBeGreaterThan(0)
    expect(wrapper.attributes('aria-label')).toBe('Reclaim worktree')
    await wrapper.get('select').setValue('week')
    expect(wrapper.emitted('update:modelValue')).toEqual([['week']])
    await wrapper.setProps({ disabled: true })
    expect((wrapper.element as HTMLSelectElement).disabled).toBe(true)
  })

  it('exposes native slider bounds and ignores disabled input', async () => {
    const wrapper = mount(GcSettingsSlider, { props: { modelValue: 4, label: 'Concurrent agents', min: 1, max: 8, step: 1 } })
    expect(wrapper.attributes()).toMatchObject({ type: 'range', min: '1', max: '8', step: '1', 'aria-label': 'Concurrent agents' })
    await wrapper.get('input').setValue('6')
    expect(wrapper.emitted('update:modelValue')).toEqual([[6]])
    await wrapper.setProps({ disabled: true })
    await wrapper.get('input').setValue('7')
    expect(wrapper.emitted('update:modelValue')).toHaveLength(1)
  })

  it('groups named settings without owning their state', () => {
    const wrapper = mount(GcSettingsGroup, { props: { title: 'Preferences' }, slots: { default: '<input aria-label="Setting" />' } })
    expect(wrapper.attributes('aria-label')).toBe('Preferences')
    expect(wrapper.get('h3').text()).toBe('Preferences')
    expect(wrapper.get('input').attributes('aria-label')).toBe('Setting')
  })
})
