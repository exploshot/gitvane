import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcPerformanceSetting from '@/components/molecules/GcPerformanceSetting.vue'
import { PERFORMANCE_FIELDS } from '@/constants/performance'

describe('GcPerformanceSetting', () => {
  it('shows bounds and emits a changed value', async () => {
    const field = PERFORMANCE_FIELDS[0]
    const wrapper = mount(GcPerformanceSetting, { props: { field, value: field.defaultValue } })
    const input = wrapper.get('input')
    expect(input.attributes('min')).toBe(String(field.min))
    expect(input.attributes('max')).toBe(String(field.max))
    await input.setValue('1000')
    expect(wrapper.emitted('change')?.[0]).toEqual([field.key, 1000])
  })
})
