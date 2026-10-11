import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'
import GcSettingsPerformance from '@/components/organisms/GcSettingsPerformance.vue'
import { PERFORMANCE_FIELDS } from '@/constants/performance'
import { useSettingsStore } from '@/stores/settings'

describe('GcSettingsPerformance', () => {
  it('renders every bounded runtime value with a compact range hint', () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsPerformance, { global: { plugins: [pinia] } })
    expect(PERFORMANCE_FIELDS.length).toBeGreaterThanOrEqual(4)
    expect(wrapper.findAll('input')).toHaveLength(PERFORMANCE_FIELDS.length)
    expect(wrapper.text()).toContain('100–5,000 · default 5,000')
    expect(wrapper.text()).toContain('ms')
    expect(wrapper.find('button').exists()).toBe(false)
  })
})
