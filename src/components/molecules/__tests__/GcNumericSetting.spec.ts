import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcNumericSetting from '@/components/molecules/GcNumericSetting.vue'
import { groupedNumericValue, numericDisplay, numericRangeHint, parseNumericSetting } from '@/utils/settingsNumbers'

const bytes = { id: 'memory', label: 'Memory', value: 1073741824, defaultValue: 1073741824,
  min: 536870912, max: 8589934592, unit: 'bytes' as const }

describe('GcNumericSetting', () => {
  it('uses one human unit chooser for values and range hints', () => {
    expect(numericDisplay(1073741824, 'bytes')).toEqual({ value: '1', suffix: 'GiB', multiplier: 1073741824 })
    expect(numericDisplay(67108864, 'bytes')).toEqual({ value: '64', suffix: 'MiB', multiplier: 1048576 })
    expect(parseNumericSetting('0.5', 1073741824, bytes.min, bytes.max)).toBe(536870912)
    expect(parseNumericSetting('1.1', 1073741824, bytes.min, bytes.max)).toBeNull()
    expect(numericRangeHint(100, 5000, 5000, 'count')).toBe('100–5,000 · default 5,000')
    expect(numericRangeHint(bytes.min, bytes.max, bytes.defaultValue, 'bytes')).toBe('512 MiB–8 GiB · default 1 GiB')
    expect(numericRangeHint(1, 1073741824, 67108864, 'bytes')).toBe('1 B–1 GiB · default 64 MiB')
    expect(numericRangeHint(1, 86400, 3600, 'seconds')).toBe('1 s–24 h · default 60 min')
    expect(numericRangeHint(1000, 120000, 15000, 'milliseconds')).toBe('1–120 s · default 15 s')
    expect(numericDisplay(15000, 'milliseconds')).toEqual({ value: '15', suffix: 's', multiplier: 1000 })
    expect(numericDisplay(1500, 'milliseconds')).toEqual({ value: '1.5', suffix: 's', multiplier: 1000 })
    expect(numericDisplay(86400, 'seconds')).toEqual({ value: '24', suffix: 'h', multiplier: 3600 })
    expect(numericDisplay(1, 'cores').suffix).toBe('core')
    expect(numericDisplay(2, 'cores').suffix).toBe('cores')
    expect(numericRangeHint(1, 8, 2, 'cores')).toBe('1–8 cores · default 2 cores')
    expect(groupedNumericValue('200000')).toBe('200,000')
  })

  it('commits on Enter or blur, clamps bounds and rejects invalid input', async () => {
    const wrapper = mount(GcNumericSetting, { props: bytes })
    expect(wrapper.get('.gc-numeric-suffix').text()).toBe('GiB')
    expect(wrapper.get('.gc-settings-range-hint').text()).toBe('512 MiB–8 GiB · default 1 GiB')
    expect(wrapper.find('[aria-label="Reset to default"]').exists()).toBe(false)
    const input = wrapper.get('input')
    await input.setValue('100')
    await input.trigger('keydown.enter')
    expect(wrapper.emitted('change')?.[0]).toEqual([bytes.max])
    await input.trigger('blur')
    expect(wrapper.emitted('change')).toHaveLength(1)
    await wrapper.setProps({ value: 536870912 })
    expect(wrapper.get('.gc-numeric-suffix').text()).toBe('MiB')
    await input.setValue('256')
    await input.trigger('blur')
    expect(wrapper.emitted('change')).toHaveLength(1)
    expect((input.element as HTMLInputElement).value).toBe('512')
    await input.setValue('bad')
    await input.trigger('blur')
    expect(wrapper.emitted('invalid')).toHaveLength(1)
  })

  it('shows Reset only for a changed value and restores the default', async () => {
    const wrapper = mount(GcNumericSetting, { props: { ...bytes, value: 536870912 } })
    await wrapper.get('[aria-label="Reset to default"]').trigger('click')
    expect(wrapper.emitted('change')?.[0]).toEqual([bytes.defaultValue])
    await wrapper.setProps({ value: bytes.defaultValue })
    expect(wrapper.find('[aria-label="Reset to default"]').exists()).toBe(false)
  })

  it('reports valid input even when the value is unchanged', async () => {
    const wrapper = mount(GcNumericSetting, { props: bytes })
    const input = wrapper.get('input')
    await input.setValue('bad')
    await input.trigger('blur')
    expect(wrapper.emitted('invalid')).toHaveLength(1)

    await input.setValue('1')
    await input.trigger('blur')

    expect(wrapper.emitted('valid')).toHaveLength(1)
    expect(wrapper.emitted('change')).toBeUndefined()
  })

  it('groups an unfocused number and edits the ungrouped value', async () => {
    const wrapper = mount(GcNumericSetting, { props: { id: 'nodes', label: 'Nodes', value: 200000,
      defaultValue: 200000, min: 10000, max: 200000, unit: 'count' } })
    const input = wrapper.get('input')
    expect((input.element as HTMLInputElement).value).toBe('200,000')
    await input.trigger('focus')
    expect((input.element as HTMLInputElement).value).toBe('200000')
    await input.setValue('150000')
    await input.trigger('blur')
    expect((input.element as HTMLInputElement).value).toBe('150,000')
    expect(wrapper.emitted('change')?.[0]).toEqual([150000])
  })

  it('renders a singular unit for one CPU core', () => {
    const wrapper = mount(GcNumericSetting, { props: { id: 'cpu', label: 'CPU cores', value: 1,
      defaultValue: 2, min: 1, max: 8, unit: 'cores' } })
    expect(wrapper.get('.gc-numeric-suffix').text()).toBe('core')
    expect(wrapper.get('.gc-settings-range-hint').text()).toBe('1–8 cores · default 2 cores')
  })
})
