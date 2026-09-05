import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import AgentActivity from '@/components/organisms/AgentActivity.vue'
import DispatchAgentCard from '@/components/organisms/DispatchAgentCard.vue'
import RecentRepositories from '@/components/organisms/RecentRepositories.vue'
import WaitingOnYou from '@/components/organisms/WaitingOnYou.vue'
import DashboardView from '@/components/views/DashboardView.vue'
import { DASHBOARD_COPY } from '@/constants/copy'
import { CLOCK_REFRESH_MS, DATE_FORMAT, RECENT_REPOSITORIES_KEY } from '@/constants/shell'

enableAutoUnmount(afterEach)
beforeEach(() => { localStorage.removeItem(RECENT_REPOSITORIES_KEY) })
afterEach(() => { vi.useRealTimers() })

describe('DashboardView', () => {
  it('shows the date and honest integration empty states without counters', () => {
    vi.useFakeTimers()
    const now = new Date(2026, 8, 4, 9)
    vi.setSystemTime(now)
    const wrapper = mount(DashboardView, { global: { plugins: [createPinia()] } })

    expect(wrapper.get('h1').text()).toBe(DASHBOARD_COPY.morning)
    expect(wrapper.get('h1 + p').text()).toBe(new Intl.DateTimeFormat(undefined, DATE_FORMAT).format(now))
    const regions = [
      wrapper.getComponent(RecentRepositories),
      wrapper.getComponent(WaitingOnYou),
      wrapper.getComponent(AgentActivity),
      wrapper.getComponent(DispatchAgentCard),
    ]
    const headings = wrapper.findAll('h2')
    expect(headings).toHaveLength(regions.length)
    expect(headings.length).toBeGreaterThan(0)
    expect(headings.map((heading) => heading.text())).toEqual([
      DASHBOARD_COPY.recent, DASHBOARD_COPY.waiting, DASHBOARD_COPY.activity, DASHBOARD_COPY.dispatch,
    ])
    expect(regions[0]!.text()).toContain(DASHBOARD_COPY.noRecent)
    expect(regions[1]!.text()).toContain(DASHBOARD_COPY.reviewEmpty)
    expect(regions[2]!.text()).toContain(DASHBOARD_COPY.activityEmpty)
    expect(regions[3]!.get('button').element.disabled).toBe(true)
  })

  it('refreshes the greeting and removes its clock on unmount', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date(2026, 8, 4, 11, 59, 59))
    const baselineTimers = vi.getTimerCount()
    const wrapper = mount(DashboardView, { global: { plugins: [createPinia()] } })
    expect(vi.getTimerCount()).toBe(baselineTimers + 1)
    expect(wrapper.get('h1').text()).toBe(DASHBOARD_COPY.morning)
    await vi.advanceTimersByTimeAsync(CLOCK_REFRESH_MS)
    expect(wrapper.get('h1').text()).toBe(DASHBOARD_COPY.afternoon)
    wrapper.unmount()
    expect(vi.getTimerCount()).toBe(baselineTimers)
  })
})
