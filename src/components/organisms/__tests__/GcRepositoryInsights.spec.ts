import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepositoryInsights from '@/components/organisms/GcRepositoryInsights.vue'
import {
  INSIGHTS_DAY_MS, INSIGHTS_HOURS, INSIGHTS_MINUTES_PER_HOUR, INSIGHTS_POLL_MS,
  INSIGHTS_SHORT_SHA_LENGTH,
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
    state: 'ready', snapshot: 'snapshot', indexedCount: 1, isComplete: true,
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
afterEach(() => { vi.useRealTimers() })

function mountInsights(repoPath: string | null = '/repo') {
  return mount(GcRepositoryInsights, { props: { repoPath }, global: { plugins: [createPinia()] } })
}

describe('repository insights', () => {
  it('polls activity building after history is complete and renders the ready cache', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: {
      snapshot: 'snapshot', indexedCount: 1, isComplete: true, totalCount: 1,
    } })
    commands.getRepositoryActivity
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'building' } })
      .mockResolvedValue({ status: 'ok', data: activity() })
    const wrapper = mountInsights()
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    await vi.advanceTimersByTimeAsync(INSIGHTS_POLL_MS)
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenCalledTimes(2)
    expect(wrapper.findAll('section[aria-label="Contribution calendar"] button:not(:disabled)').length).toBeGreaterThanOrEqual(1)
  })

  it('drops older range and selection replies after newer queries finish', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    const pending: Array<(value: unknown) => void> = []
    commands.getRepositoryActivity.mockImplementation(() => new Promise<unknown>(resolve => { pending.push(resolve) }))
    await wrapper.get('[data-ui="insights.from"]').setValue(String(today - 1))
    await wrapper.get('[data-ui="insights.from"]').setValue(String(today))
    expect(pending.length).toBe(2)
    pending[1]?.({ status: 'ok', data: activity() })
    await flushPromises()
    pending[0]?.({ status: 'ok', data: { state: 'unavailable', reason: 'cache' } })
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    await wrapper.get('section[aria-label="Contribution calendar"] button:not(:disabled)').trigger('click')
    await wrapper.get('section[aria-label="Commit times (UTC)"] button:not(:disabled)').trigger('click')
    expect(pending.length).toBe(4)
    pending[3]?.({ status: 'ok', data: activity(true) })
    await flushPromises()
    pending[2]?.({ status: 'ok', data: {
      ...activity(true), matches: { commits: [{ ...commit, sha: 'b'.repeat(sha.length) }], hasMore: false },
    } })
    await flushPromises()
    expect(wrapper.findAll('[data-ui="insights.matches"] button').length).toBe(1)
    expect(wrapper.get('[data-ui="insights.matches"] button').text()).toContain(sha.slice(0, INSIGHTS_SHORT_SHA_LENGTH))
  })

  it('renders a typed unavailable state once when the repository disappears', async () => {
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: { code: 'repository_not_found', message: 'gone' } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(true)
    expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
    expect(commands.getRepositoryActivity).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="insights.from"]').setValue(String(today))
    await wrapper.get('[role="group"] button:not([aria-pressed="true"])').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(true)
    expect(commands.getRepositoryActivity).not.toHaveBeenCalled()
  })

  it('keeps a typed unavailable activity visible while a changed filter reloads', async () => {
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'ok', data: {
      state: 'unavailable', reason: 'repository',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(true)
    commands.getRepositoryActivity.mockReturnValueOnce(new Promise(() => {}))
    await wrapper.get('[data-ui="insights.from"]').setValue(String(today))
    expect(commands.getRepositoryActivity).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(true)
  })

  it.each(['remote_session_unavailable', 'remote_peer_closed'])(
    'renders unavailable when the remote session closes during an activity read (%s)', async code => {
      commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'error', error: {
        code, message: 'Remote session closed',
      } })
      const wrapper = mountInsights()
      await flushPromises()
      expect(commands.getRepositoryActivity).toHaveBeenCalledTimes(1)
      expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(true)
      expect(wrapper.find('[data-ui="insights.unavailable"]').text()).not.toContain('remote session')
      expect(wrapper.find('[data-ui="insights.failure"]').exists()).toBe(false)
    },
  )

  it('keeps a remote protocol mismatch as a failure', async () => {
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Remote result mismatch',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain('transport: Remote result mismatch')
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
  })

  it('preserves a session scope refusal on an activity read', async () => {
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository access denied',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain('repository_not_in_session: Repository access denied')
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
  })

  it('preserves a typed status failure instead of reporting repository loss', async () => {
    commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: {
      code: 'validation', message: 'Invalid index request',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain('validation: Invalid index request')
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    expect(commands.getRepositoryActivity).not.toHaveBeenCalled()
  })

  it('preserves a typed activity failure instead of reporting repository loss', async () => {
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'error', error: {
      code: 'validation', message: 'Invalid date range',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain('validation: Invalid date range')
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
  })

  it('preserves a provider 404 during activity as a failure', async () => {
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'error', error: {
      code: 'provider_not_found', message: 'Requested item was deleted',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe('provider_not_found: Requested item was deleted')
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
  })

  it('preserves a typed progress failure instead of reporting repository loss', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'ok', data: { state: 'building' } })
    commands.getCommitIndexProgress.mockResolvedValueOnce({ status: 'error', error: {
      code: 'validation', message: 'Invalid history token',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    await vi.advanceTimersByTimeAsync(INSIGHTS_POLL_MS)
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain('validation: Invalid history token')
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(1)
  })

  it('drops an older progress failure after a newer activity query completes', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'ok', data: { state: 'building' } })
    let resolveProgress: (value: unknown) => void = () => {}
    commands.getCommitIndexProgress.mockReturnValueOnce(new Promise(resolve => { resolveProgress = resolve }))
    const wrapper = mountInsights()
    await flushPromises()
    await vi.advanceTimersByTimeAsync(INSIGHTS_POLL_MS)
    await wrapper.get('[data-ui="insights.from"]').setValue(String(today))
    await flushPromises()
    resolveProgress({ status: 'error', error: { code: 'validation', message: 'Old progress failed' } })
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.failure"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    expect(wrapper.findAll('section[aria-label="Contribution calendar"] button:not(:disabled)').length).toBeGreaterThanOrEqual(1)
  })

  it('drops an older index status after another repository becomes ready', async () => {
    let resolveOld: (value: unknown) => void = () => {}
    commands.getCommitIndexStatus.mockReturnValueOnce(new Promise(resolve => { resolveOld = resolve }))
    commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: {
      snapshot: 'snapshot', indexedCount: 1, isComplete: true, totalCount: 1,
    } })
    const wrapper = mountInsights('/older')
    await wrapper.setProps({ repoPath: '/newer' })
    await flushPromises()
    resolveOld({ status: 'error', error: { code: 'validation', message: 'Old repository failed' } })
    await flushPromises()
    expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-ui="insights.failure"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    expect(wrapper.findAll('section[aria-label="Contribution calendar"] button:not(:disabled)').length).toBeGreaterThanOrEqual(1)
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
