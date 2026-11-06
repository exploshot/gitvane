import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcRadio from '@/components/atoms/GcRadio.vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcToggle from '@/components/atoms/GcToggle.vue'

const options = [{ value: 'day', label: 'After 24 hours' }, { value: 'week', label: 'After a week' }] as const

describe('Settings control atoms', () => {
  it('mounts all optional form-field controls without injection warnings', () => {
    const warnings: string[] = []
    const config = { warnHandler: (message: string) => { warnings.push(message) } }
    const controls = [
      mount(GcTextInput, { global: { config } }).element,
      mount(GcSelect, { global: { config } }).element,
      mount(GcToggle, { props: { id: 'standalone-toggle', checked: false }, global: { config } }).get('input').element,
      mount(GcCheckbox, { props: { modelValue: false, label: 'Standalone checkbox' }, global: { config } }).element,
      mount(GcRadio, { props: { value: 'standalone', checked: false }, global: { config } }).element,
      mount(GcTextarea, { global: { config } }).element,
    ]
    expect(controls).toHaveLength(6)
    for (const control of controls) expect(control.getAttribute('aria-describedby')).toBeNull()
    expect(warnings).toEqual([])
  })

  it('labels text input, emits edits, and exposes invalid and disabled states', async () => {
    const wrapper = mount(GcTextInput, { props: { modelValue: '', label: 'Search settings', type: 'search', variant: 'settings' } })
    expect(wrapper.attributes('aria-label')).toBe('Search settings')
    expect(wrapper.attributes('type')).toBe('search')
    await wrapper.setValue('appearance')
    expect(wrapper.emitted('update:modelValue')).toEqual([['appearance']])
    await wrapper.setProps({ disabled: true, invalid: true })
    expect(wrapper.attributes('disabled')).toBeDefined()
    expect(wrapper.attributes('aria-invalid')).toBe('true')
  })

  it('uses native checkbox state for a labelled boolean setting', async () => {
    const wrapper = mount(GcCheckbox, { props: { modelValue: false, label: 'Amend' } })
    expect(wrapper.attributes('type')).toBe('checkbox')
    expect(wrapper.attributes('aria-label')).toBe('Amend')
    await wrapper.setValue(true)
    expect(wrapper.emitted('update:modelValue')).toEqual([[true]])
    await wrapper.setProps({ modelValue: true, disabled: true })
    expect((wrapper.element as HTMLInputElement).checked).toBe(true)
    expect((wrapper.element as HTMLInputElement).disabled).toBe(true)
  })

  it('renders the supplied select choices and emits the selected value', async () => {
    const wrapper = mount(GcSelect, { props: { modelValue: 'day', label: 'Reclaim worktree', options, variant: 'settings' } })
    expect(wrapper.findAll('option')).toHaveLength(options.length)
    expect(wrapper.findAll('option').length).toBeGreaterThan(0)
    expect(wrapper.attributes('role')).toBe('combobox')
    expect(wrapper.attributes('aria-label')).toBe('Reclaim worktree')
    await wrapper.get('select').setValue('week')
    expect(wrapper.emitted('update:modelValue')).toEqual([['week']])
    await wrapper.setProps({ disabled: true })
    expect(wrapper.attributes('aria-disabled')).toBe('true')
    expect((wrapper.get('select').element as HTMLSelectElement).disabled).toBe(true)
  })

  it('owns the raised and sunken control frames', () => {
    const input = mount(GcTextInput, { props: { surface: 'sunken' } })
    const select = mount(GcSelect, { props: { surface: 'raised' } })
    const textarea = mount(GcTextarea, { props: { surface: 'raised' } })
    expect(input.classes()).toEqual(expect.arrayContaining(['gc-text-input-surface', 'gc-text-input-sunken']))
    expect(select.classes()).toContain('gc-select-surface')
    expect(textarea.classes()).toContain('gc-textarea-surface')
    expect(select.classes()).not.toContain('gc-select-sunken')
  })

  it('groups named settings without owning their state', () => {
    const wrapper = mount(GcSettingsGroup, { props: { title: 'Preferences' }, slots: { default: '<input aria-label="Setting" />' } })
    expect(wrapper.attributes('aria-label')).toBe('Preferences')
    expect(wrapper.get('h3').text()).toBe('Preferences')
    expect(wrapper.get('input').attributes('aria-label')).toBe('Setting')
  })
})
