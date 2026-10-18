import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'
import GcSettingsPerformance from '@/components/organisms/GcSettingsPerformance.vue'
import { PERFORMANCE_FIELDS } from '@/constants/performance'
import { NUMERIC_SETTING_COPY, SETTINGS_VALIDATION_MESSAGE_IDENTITY } from '@/constants/settings'
import { useMessagesStore } from '@/stores/messages'
import { useSettingsStore } from '@/stores/settings'

describe('GcSettingsPerformance', () => {
  it('renders every bounded runtime value with a compact range hint', () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsPerformance, { global: { plugins: [pinia] } })
    expect(PERFORMANCE_FIELDS.length).toBeGreaterThanOrEqual(4)
    expect(wrapper.findAll('input')).toHaveLength(PERFORMANCE_FIELDS.length)
    const history = wrapper.get('#graphPageSize')
    const historyRow = history.element.closest('.gc-settings-row')
    expect(historyRow).not.toBeNull()
    const description = historyRow!.querySelector('.gc-settings-description')
    const range = historyRow!.querySelector('.gc-settings-range-hint')
    expect(description?.textContent).toBe(PERFORMANCE_FIELDS.find(field => field.key === 'graphPageSize')?.hint)
    expect(description?.id).toBeTruthy()
    expect(range?.id).toBeTruthy()
    expect(history.attributes('aria-describedby')).toBe(`${description!.id} ${range!.id}`)
    expect(wrapper.text()).toContain('100–5,000 · default 5,000')
    expect((wrapper.get('#refreshIntervalMs').element as HTMLInputElement).value).toBe('15')
    expect(wrapper.get('#refreshIntervalMs').element.nextElementSibling?.textContent).toBe('s')
    expect(wrapper.text()).toContain('5–120 s · default 15 s')
    expect(wrapper.find('button').exists()).toBe(false)
  })

  it('publishes invalid numeric input once through settings', async () => {
    const pinia = createPinia()
    useSettingsStore(pinia).loaded = true
    const wrapper = mount(GcSettingsPerformance, { global: { plugins: [pinia] } })
    const input = wrapper.get('#graphPageSize')
    await input.setValue('bad')
    await input.trigger('blur')
    expect(useMessagesStore(pinia).items).toHaveLength(1)
    expect(useMessagesStore(pinia).items[0]).toMatchObject({
      key: SETTINGS_VALIDATION_MESSAGE_IDENTITY.numeric('performance', 'graphPageSize'),
      severity: 'error', text: NUMERIC_SETTING_COPY.invalid, count: 1,
    })
    wrapper.unmount()
  })
})
