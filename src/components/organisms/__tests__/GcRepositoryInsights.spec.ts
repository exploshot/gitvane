import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepositoryInsights from '@/components/organisms/GcRepositoryInsights.vue'
import {
  INSIGHTS_DAY_MS, INSIGHTS_HOURS, INSIGHTS_MINUTES_PER_HOUR,
  INSIGHTS_SECONDS_PER_MINUTE, INSIGHTS_WEEKDAYS,
} from '@/constants/repositoryInsights'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getRepositoryActivity: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const today = Math.floor(Date.now() / INSIGHTS_DAY_MS)
const sha = 'a'.repeat(40)
const commit = { sha, summary: 'A repository commit',
  timestamp: today * INSIGHTS_DAY_MS / (INSIGHTS_SECONDS_PER_MINUTE * INSIGHTS_MINUTES_PER_HOUR),
  additions: 7, deletions: 2 }

function activity(selection: unknown = null) {
  const weekday = (today + 3) % INSIGHTS_WEEKDAYS.length
  return {
    state: 'available', snapshot: 'snapshot', indexedCount: 1, isComplete: true,
    calendar: [{ day: today, commits: 1, additions: 7, deletions: 2 }],
    punchCard: Array.from({ length: INSIGHTS_WEEKDAYS.length * INSIGHTS_HOURS }, (_, index) => ({
      weekday: Math.floor(index / INSIGHTS_HOURS), hour: index % INSIGHTS_HOURS,
      commits: index === weekday * INSIGHTS_HOURS ? 1 : 0,
    })),
    volume: [{ startDay: today, commits: 1, additions: 7, deletions: 2 }],
    largest: [commit],
    matches: selection === null ? null : { commits: [commit], hasMore: false },
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'snapshot', indexedCount: 1, isComplete: true, totalCount: 1 } })
  commands.getRepositoryActivity.mockImplementation((_repo: string, _snapshot: string, query: { selection: unknown }) =>
    Promise.resolve({ status: 'ok', data: activity(query.selection) }))
})

function mountInsights(repoPath: string | null = '/repo') {
  return mount(GcRepositoryInsights, { props: { repoPath }, global: { plugins: [createPinia()] } })
}

describe('repository insights', () => {
  it('renders a typed unavailable state once when the repository disappears', async () => {
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: { code: 'repository_not_found', message: 'gone' } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(true)
    expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
    expect(commands.getRepositoryActivity).not.toHaveBeenCalled()
  })

  it('brushes every chart and opens matching commits from the calendar', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    expect(wrapper.findAll('section[aria-label="Contribution calendar"] button:not(:disabled)').length).toBeGreaterThanOrEqual(1)
    expect(wrapper.findAll('section[aria-label="Commit times (UTC)"] button:not(:disabled)').length).toBeGreaterThanOrEqual(1)
    expect(wrapper.findAll('section[aria-label="Commit volume"] button').length).toBeGreaterThanOrEqual(1)
    expect(wrapper.findAll('section[aria-label="Lines added and deleted"] button').length).toBeGreaterThanOrEqual(2)
    expect(wrapper.findAll('section[aria-label="Largest commits"] button').length).toBeGreaterThanOrEqual(1)
    await wrapper.get('[data-ui="insights.from"]').setValue(String(today))
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenLastCalledWith('/repo', 'snapshot', expect.objectContaining({ fromDay: today, throughDay: today }))
    await wrapper.get('section[aria-label="Contribution calendar"] button:not(:disabled)').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenLastCalledWith('/repo', 'snapshot', expect.objectContaining({
      selection: expect.objectContaining({ fromDay: today, throughDay: today, weekday: null, hour: null }),
    }))
    expect(wrapper.findAll('[data-ui="insights.matches"] button').length).toBeGreaterThanOrEqual(1)
    await wrapper.get('[data-ui="insights.matches"] button').trigger('click')
    expect(wrapper.emitted('openCommit')).toEqual([[sha]])
  })

  it('uses the same selection query for punch, volume, and churn cells', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    await wrapper.get('section[aria-label="Commit times (UTC)"] button:not(:disabled)').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenLastCalledWith('/repo', 'snapshot', expect.objectContaining({
      selection: expect.objectContaining({ hour: 0, weekday: (today + 3) % INSIGHTS_WEEKDAYS.length }),
    }))
    await wrapper.get('section[aria-label="Commit volume"] button').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenLastCalledWith('/repo', 'snapshot', expect.objectContaining({
      selection: expect.objectContaining({ fromDay: today, weekday: null, hour: null }),
    }))
    await wrapper.get('section[aria-label="Lines added and deleted"] button').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenLastCalledWith('/repo', 'snapshot', expect.objectContaining({
      selection: expect.objectContaining({ fromDay: today, weekday: null, hour: null }),
    }))
  })

  it('renders zero churn with zero height', async () => {
    commands.getRepositoryActivity.mockResolvedValue({
      status: 'ok',
      data: { ...activity(), volume: [{ startDay: today, commits: 1, additions: 7, deletions: 0 }] },
    })
    const wrapper = mountInsights()
    await flushPromises()
    const bars = wrapper.findAll('section[aria-label="Lines added and deleted"] button')
    expect(bars.length).toBeGreaterThanOrEqual(2)
    expect(bars[1]?.attributes('style')).toContain('height: 0%')
    expect(bars[1]?.attributes('disabled')).toBeDefined()
  })
})
