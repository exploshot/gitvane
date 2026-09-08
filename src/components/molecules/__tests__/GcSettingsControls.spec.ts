import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { defineComponent, ref } from 'vue'

import GcSettingsDangerZone from '@/components/molecules/GcSettingsDangerZone.vue'
import GcSettingsRadioCard from '@/components/molecules/GcSettingsRadioCard.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import GcSettingsStepper from '@/components/molecules/GcSettingsStepper.vue'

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

  it('steps within bounds and accepts native number edits without submitting a form', async () => {
    const wrapper = mount(GcSettingsStepper, { props: { modelValue: 2, label: 'Pool size', min: 1, max: 3, step: 1 } })
    const decrease = wrapper.get('button[aria-label="Decrease Pool size"]')
    const increase = wrapper.get('button[aria-label="Increase Pool size"]')
    expect(increase.attributes('type')).toBe('button')
    await increase.trigger('click')
    expect(wrapper.emitted('update:modelValue')).toEqual([[3]])
    await wrapper.setProps({ modelValue: 3 })
    expect(increase.attributes('disabled')).toBeDefined()
    await decrease.trigger('click')
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual([2])
    await wrapper.setProps({ modelValue: 1 })
    expect(decrease.attributes('disabled')).toBeDefined()
    await wrapper.get('input').setValue('2')
    expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual([2])
    const emitted = wrapper.emitted('update:modelValue')?.length
    await wrapper.get('input').setValue('99')
    expect(wrapper.emitted('update:modelValue')).toHaveLength(emitted!)
    await wrapper.setProps({ disabled: true })
    expect(wrapper.get('input').attributes('disabled')).toBeDefined()
    expect(increase.attributes('disabled')).toBeDefined()
  })

  it('keeps radio cards mutually exclusive with native labels and policy descriptions', async () => {
    const wrapper = mount(defineComponent({
      components: { GcSettingsRadioCard },
      setup() { return { policy: ref('isolated') } },
      template: `<div><GcSettingsRadioCard v-model="policy" name="policy" value="isolated" label="Isolated" description="Own worktree only" /><GcSettingsRadioCard v-model="policy" name="policy" value="read" label="Read-only" description="No writes" /><GcSettingsRadioCard v-model="policy" name="policy" value="all" label="Unrestricted" description="Disabled by policy" disabled /></div>`,
    }))
    const radios = wrapper.findAll<HTMLInputElement>('input[type="radio"]')
    expect(radios).toHaveLength(3)
    expect(radios[0].element.checked).toBe(true)
    await radios[1].setValue()
    expect(radios[0].element.checked).toBe(false)
    expect(radios[1].element.checked).toBe(true)
    expect(radios[1].attributes('aria-description')).toBe('No writes')
    expect(radios[2].element.disabled).toBe(true)
  })

  it('associates a settings row label with its control and describes unavailable rows', () => {
    const wrapper = mount(GcSettingsRow, { props: { label: 'Restore', description: 'Previous session', controlId: 'restore', disabled: true }, slots: { default: '<input id="restore" />' } })
    expect(wrapper.get('label').attributes('for')).toBe(wrapper.get('input').attributes('id'))
    expect(wrapper.get('p').text()).toBe('Previous session')
    expect(wrapper.attributes('aria-disabled')).toBe('true')
  })

  it('delegates a danger action exactly once and names the disabled reason', async () => {
    const wrapper = mount(GcSettingsDangerZone, { props: { title: 'Reset cache', description: 'Deletes derived data', actionLabel: 'Reset', disabled: true, disabledReason: 'Store is busy' } })
    const action = wrapper.get('button')
    expect(action.attributes('type')).toBe('button')
    expect(action.attributes('aria-description')).toBe('Store is busy')
    await action.trigger('click')
    expect(wrapper.emitted('action')).toBeUndefined()
    await wrapper.setProps({ disabled: false })
    await action.trigger('click')
    expect(wrapper.emitted('action')).toEqual([[]])
  })
})
