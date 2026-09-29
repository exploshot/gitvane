import { afterEach, describe, expect, it, vi } from 'vitest'

import { UI_LOCALE } from '@/constants/locale'
import { OPENED_DATE_FORMAT, RECENT_REPOSITORIES_KEY } from '@/constants/shell'

import { DASHBOARD_CHECKED_TIME_FORMAT } from '@/constants/dashboard'

const GERMAN_HOST_LOCALE = 'de-DE'
const DAYS_AGO = 21
const SECONDS_PER_DAY = 86_400
const MILLISECONDS_PER_SECOND = 1_000
const NOW_MILLISECONDS = 1_700_000_000_000

afterEach(() => {
  localStorage.removeItem(RECENT_REPOSITORIES_KEY)
  vi.useRealTimers()
  vi.restoreAllMocks()
  vi.resetModules()
})

describe('English UI formatting on a German host', () => {
  it('constructs both dashboard date formats with the UI locale', async () => {
    vi.useFakeTimers()
    const date = new Date(2026, 8, 26)
    vi.setSystemTime(date)
    const NativeDateTimeFormat = Intl.DateTimeFormat
    const dateFormat = vi.spyOn(Intl, 'DateTimeFormat').mockImplementation((locale, options) =>
      new NativeDateTimeFormat(locale === undefined ? GERMAN_HOST_LOCALE : locale, options))
    const { mount } = await import('@vue/test-utils')
    const { createPinia } = await import('pinia')
    const { useRecentRepositories } = await import('@/composables/useRecentRepositories')
    const Dashboard = (await import('@/components/views/GcDashboardView.vue')).default
    const pinia = createPinia()
    const wrapper = mount(Dashboard, { global: { plugins: [pinia] } })
    useRecentRepositories(pinia).recordRepository('/qa/gitvane', date.getTime())
    await wrapper.vm.$nextTick()

    expect(dateFormat).toHaveBeenCalledWith(UI_LOCALE, DASHBOARD_CHECKED_TIME_FORMAT)
    expect(dateFormat).toHaveBeenCalledWith(UI_LOCALE, OPENED_DATE_FORMAT)
    expect(wrapper.get('time').text()).toBe('Last opened Sep 26')
    wrapper.unmount()
  })

  it('spells relative commit time in English beside the English short form', async () => {
    const NativeRelativeTimeFormat = Intl.RelativeTimeFormat
    const relativeFormat = vi.spyOn(Intl, 'RelativeTimeFormat').mockImplementation((locale, options) =>
      new NativeRelativeTimeFormat(locale === undefined ? GERMAN_HOST_LOCALE : locale, options))
    const { relativeLong, relativeShort } = await import('@/composables/useRelativeTime')
    const timestampSeconds = NOW_MILLISECONDS / MILLISECONDS_PER_SECOND - DAYS_AGO * SECONDS_PER_DAY

    expect(relativeFormat).toHaveBeenCalledWith(UI_LOCALE, { numeric: 'auto' })
    expect(relativeLong(timestampSeconds, NOW_MILLISECONDS)).toBe('21 days ago')
    expect(relativeShort(timestampSeconds, NOW_MILLISECONDS)).toBe('21d ago')
  })
})
