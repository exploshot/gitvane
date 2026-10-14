import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterAll, afterEach, describe, expect, it, vi } from 'vitest'

import GcDashboardView from '@/components/views/GcDashboardView.vue'
import { relativeLong, relativeShort } from '@/composables/useRelativeTime'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { DASHBOARD_CHECKED_TIME_FORMAT } from '@/constants/dashboard'
import { UI_LOCALE } from '@/constants/locale'
import { currentRecentRepositoriesKey, OPENED_DATE_FORMAT } from '@/constants/shell'

const germanHost = vi.hoisted(() => {
  const locale = 'de-DE'
  const NativeDateTimeFormat = Intl.DateTimeFormat
  const NativeRelativeTimeFormat = Intl.RelativeTimeFormat
  return {
    dateFormat: vi.spyOn(Intl, 'DateTimeFormat').mockImplementation((requested, options) =>
      new NativeDateTimeFormat(requested === undefined ? locale : requested, options)),
    relativeFormat: vi.spyOn(Intl, 'RelativeTimeFormat').mockImplementation((requested, options) =>
      new NativeRelativeTimeFormat(requested === undefined ? locale : requested, options)),
  }
})

const DAYS_AGO = 21
const SECONDS_PER_DAY = 86_400
const NOW_MILLISECONDS = 1_700_000_000_000

afterEach(() => {
  localStorage.removeItem(currentRecentRepositoriesKey()!)
  vi.useRealTimers()
})
afterAll(() => {
  germanHost.dateFormat.mockRestore()
  germanHost.relativeFormat.mockRestore()
})

describe('English UI formatting on a German host', () => {
  it('constructs both dashboard date formats with the UI locale', async () => {
    vi.useFakeTimers()
    const date = new Date(2026, 8, 26)
    vi.setSystemTime(date)
    const pinia = createPinia()
    const wrapper = mount(GcDashboardView, { global: { plugins: [pinia] } })
    useRecentRepositories(pinia).recordRepository('/qa/gitvane', date.getTime())
    await wrapper.vm.$nextTick()

    expect(germanHost.dateFormat).toHaveBeenCalledWith(UI_LOCALE, DASHBOARD_CHECKED_TIME_FORMAT)
    expect(germanHost.dateFormat).toHaveBeenCalledWith(UI_LOCALE, OPENED_DATE_FORMAT)
    expect(wrapper.get('time').text()).toBe('Last opened Sep 26')
    wrapper.unmount()
  })

  it('spells relative commit time in English beside the English short form', () => {
    const timestampSeconds = NOW_MILLISECONDS / MILLISECONDS_PER_SECOND - DAYS_AGO * SECONDS_PER_DAY

    expect(germanHost.relativeFormat).toHaveBeenCalledWith(UI_LOCALE, { numeric: 'auto' })
    expect(relativeLong(timestampSeconds, NOW_MILLISECONDS)).toBe('21 days ago')
    expect(relativeShort(timestampSeconds, NOW_MILLISECONDS)).toBe('21d ago')
  })
})
