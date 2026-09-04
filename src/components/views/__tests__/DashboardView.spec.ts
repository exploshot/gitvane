import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'

import DashboardView from '@/components/views/DashboardView.vue'
import { DASHBOARD_COPY } from '@/constants/copy'
import { DATE_FORMAT } from '@/constants/shell'

enableAutoUnmount(afterEach)
afterEach(() => { vi.useRealTimers() })

describe('DashboardView', () => {
  it('shows the date and honest integration empty states without counters', () => {
    vi.useFakeTimers()
    const now = new Date(2026, 8, 4, 9)
    vi.setSystemTime(now)
    const wrapper = mount(DashboardView, { global: { plugins: [createPinia()] } })

    expect(wrapper.get('h1').text()).toBe(DASHBOARD_COPY.morning)
    expect(wrapper.get('h1 + p').text()).toBe(new Intl.DateTimeFormat(undefined, DATE_FORMAT).format(now))
    expect(wrapper.text()).toContain(DASHBOARD_COPY.reviewEmpty)
    expect(wrapper.text()).toContain(DASHBOARD_COPY.activityEmpty)
    expect(wrapper.text()).toContain(DASHBOARD_COPY.recent)
    expect(wrapper.text()).toContain(DASHBOARD_COPY.dispatch)
  })
})
