import { SHORT_OID_LENGTH } from '@/constants/oid'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepositoryInsights from '@/components/organisms/GcRepositoryInsights.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import {
  INSIGHTS_CALENDAR_MAX_CELL, INSIGHTS_CALENDAR_SIDE_BY_SIDE_MAX_WEEKS,
  INSIGHTS_COPY, INSIGHTS_DATE_PRESETS, INSIGHTS_DAY_MS, INSIGHTS_HOURS, INSIGHTS_MESSAGE_IDENTITY, INSIGHTS_MINUTES_PER_HOUR,
  INSIGHTS_POLL_MS, INSIGHTS_PUNCH_MIN_RADIUS,
  INSIGHTS_SECONDS_PER_MINUTE, INSIGHTS_WEEKDAYS,
} from '@/constants/repositoryInsights'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getRepositoryActivity: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const today = Math.floor(Date.now() / INSIGHTS_DAY_MS)
const YEAR_DAYS = 365
const sha = 'a'.repeat(40)
const commit = { sha, summary: 'A repository commit', author: 'Author',
  timestamp: today * INSIGHTS_DAY_MS / (INSIGHTS_SECONDS_PER_MINUTE * INSIGHTS_MINUTES_PER_HOUR),
  additions: 7, deletions: 2 }

function activity(selection: unknown = null) {
  const weekday = (today + 3) % INSIGHTS_WEEKDAYS.length
  return {
    state: 'ready', snapshot: 'snapshot', indexedCount: 1, isComplete: true,
    countsComplete: true, lineIndexedCount: 1, linesComplete: true,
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
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals() })

function mountInsights(repoPath: string | null = '/repo') {
  return mount(GcRepositoryInsights, { props: { repoPath }, global: { plugins: [createPinia()] } })
}

describe('repository insights', () => {
  it('shows one OID tooltip without a native title on the largest commit row', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    const row = wrapper.get('.insights-largest-list .gc-list-row')
    const token = row.getComponent(GcOidToken)
    expect(token.element.closest('[title]')).toBeNull()
    await token.get('span').trigger('mouseenter')
    await flushPromises()
    const tooltips = document.querySelectorAll('[role="tooltip"]')
    expect(tooltips).toHaveLength(1)
    expect(tooltips[0]?.textContent).toBe(sha)
  })

  it('keeps commit charts available while line statistics build', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'ok', data: {
      ...activity(), isComplete: false, countsComplete: true, lineIndexedCount: 0, linesComplete: false,
      calendar: [{ day: today, commits: 1, additions: 0, deletions: 0 }],
      largest: [],
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.text()).not.toContain('Building')
    expect(wrapper.text()).not.toContain('Updating the selected range')
    expect(wrapper.findAll('section[aria-label="Contribution calendar"] button:not(:disabled)').length).toBeGreaterThanOrEqual(1)
    expect(wrapper.find('section[aria-label="Largest commits"]').exists()).toBe(false)
    await vi.advanceTimersByTimeAsync(INSIGHTS_POLL_MS)
    await flushPromises()
    expect(wrapper.find('section[aria-label="Largest commits"]').exists()).toBe(true)
  })
  it('keeps the Background jobs task active across partial ready polls', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const pinia = createPinia()
    commands.getRepositoryActivity
      .mockResolvedValueOnce({ status: 'ok', data: { ...activity(), isComplete: false } })
      .mockResolvedValueOnce({ status: 'ok', data: activity() })
    const wrapper = mount(GcRepositoryInsights, { props: { repoPath: '/repo' }, global: { plugins: [pinia] } })
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ kind: 'refresh', repoPath: '/repo', identityKey: null, outcome: null })
    const taskId = tasks.tasks[0]?.id
    await flushPromises()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.id).toBe(taskId)
    await vi.advanceTimersByTimeAsync(INSIGHTS_POLL_MS)
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
    wrapper.unmount()
  })
  it('withholds count charts until activity counts are complete', async () => {
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'ok', data: {
      ...activity(), isComplete: false, countsComplete: false, lineIndexedCount: 0,
      linesComplete: false, calendar: [], punchCard: [], volume: [], largest: [],
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('.insights-stats').exists()).toBe(false)
    expect(wrapper.find('section[aria-label="Contribution calendar"]').exists()).toBe(false)
    expect(wrapper.find('section[aria-label="Commit times (UTC)"]').exists()).toBe(false)
    expect(wrapper.find('section[aria-label="Commit volume"]').exists()).toBe(false)
  })
  it('tracks query refresh in Background jobs with repository identity and completion', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const pinia = createPinia()
    commands.getRepositoryActivity
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'building' } })
      .mockResolvedValue({ status: 'ok', data: activity() })
    const wrapper = mount(GcRepositoryInsights, { props: { repoPath: '/repo' }, global: { plugins: [pinia] } })
    await flushPromises()
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.tasks).toMatchObject([{ kind: 'refresh', repoPath: '/repo', identityKey: null, outcome: null }])
    await vi.advanceTimersByTimeAsync(INSIGHTS_POLL_MS)
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
    wrapper.unmount()
  })
  it('reports query refresh failure to Background jobs and the message centre', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const pinia = createPinia()
    commands.getRepositoryActivity
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'building' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'validation', message: 'Invalid history token' } })
    const wrapper = mount(GcRepositoryInsights, { props: { repoPath: '/repo' }, global: { plugins: [pinia] } })
    await flushPromises()
    await vi.advanceTimersByTimeAsync(INSIGHTS_POLL_MS)
    await flushPromises()
    expect(useBackgroundTasksStore(pinia).failures).toMatchObject([
      { kind: 'refresh', repoPath: '/repo', message: 'validation: Invalid history token' },
    ])
    const published = useMessagesStore(pinia).items.filter(item => item.text === 'validation: Invalid history token')
    expect(published).toHaveLength(1)
    expect(published[0]?.key).toBe(JSON.stringify(['repository-insights', '/repo', 'validation']))
    expect(published[0]?.count).toBe(1)
    wrapper.unmount()
  })
  it('tracks a pending filter query and reports its failure', async () => {
    const pinia = createPinia()
    const wrapper = mount(GcRepositoryInsights, { props: { repoPath: '/repo' }, global: { plugins: [pinia] } })
    await flushPromises()
    let finish: ((value: unknown) => void) | undefined
    commands.getRepositoryActivity.mockImplementationOnce(() => new Promise<unknown>(resolve => { finish = resolve }))
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date((today - 1) * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.tasks).toMatchObject([{ kind: 'refresh', repoPath: '/repo', identityKey: null, outcome: null }])
    finish?.({ status: 'error', error: { code: 'validation', message: 'Invalid history token' } })
    await flushPromises()
    expect(tasks.failures).toMatchObject([
      { kind: 'refresh', repoPath: '/repo', message: 'validation: Invalid history token' },
    ])
    expect(useMessagesStore(pinia).items).toMatchObject([
      { severity: 'error', text: 'validation: Invalid history token' },
    ])
    wrapper.unmount()
  })
  it('polls activity building after history is complete and renders the ready cache', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    commands.getRepositoryActivity
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'building' } })
      .mockResolvedValue({ status: 'ok', data: activity() })
    const wrapper = mountInsights()
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="insights.loading"]').exists()).toBe(true)
    expect(wrapper.text()).not.toContain('No commits in this date range.')
    await vi.advanceTimersByTimeAsync(INSIGHTS_POLL_MS)
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenCalledTimes(2)
    expect(wrapper.findAll('section[aria-label="Contribution calendar"] button:not(:disabled)').length).toBeGreaterThanOrEqual(1)
    expect(wrapper.get('section[aria-label="Commit times (UTC)"] .insights-frame-heading').find('p').exists()).toBe(false)
  })

  it('drops older range and selection replies after newer queries finish', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    const pending: Array<(value: unknown) => void> = []
    commands.getRepositoryActivity.mockImplementation(() => new Promise<unknown>(resolve => { pending.push(resolve) }))
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date((today - 1) * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date(today * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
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
    expect(wrapper.get('[data-ui="insights.matches"] button').text()).toContain(sha.slice(0, SHORT_OID_LENGTH))
  })

  it('renders a typed unavailable state once when the repository disappears', async () => {
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: { code: 'repository_not_found', message: 'gone' } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(true)
    expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
    expect(commands.getRepositoryActivity).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date(today * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
    await wrapper.get('[role="tablist"] button:not([aria-selected="true"])').trigger('click')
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
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date(today * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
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
      expect(wrapper.find('[data-ui="insights.unavailable"]').text()).not.toContain('Remote session closed')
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
    const failures = useMessagesStore().items.filter(item => item.text === 'validation: Invalid index request')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    expect(commands.getRepositoryActivity).not.toHaveBeenCalled()
  })

  it('preserves a typed activity failure instead of reporting repository loss', async () => {
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'error', error: {
      code: 'validation', message: 'Invalid date range',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      key: JSON.stringify([INSIGHTS_MESSAGE_IDENTITY, '/repo', 'validation']),
      severity: 'error', text: 'validation: Invalid date range', count: 1,
    })])
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
  })

  it('does not journal a superseded index read', async () => {
    commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: {
      code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'old index read',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.failure"]').exists()).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

  it('does not journal a rejected superseded activity read', async () => {
    commands.getRepositoryActivity.mockRejectedValueOnce({
      code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'old activity read',
    })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('[data-ui="insights.failure"]').exists()).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

  it.each([null, ''])('reports one malformed index snapshot through its store (%s)', async snapshot => {
    const pinia = createPinia()
    commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: {
      snapshot, indexedCount: 1, isComplete: true, totalCount: 1,
    } })
    const wrapper = mount(GcRepositoryInsights, { props: { repoPath: '/repo' }, global: { plugins: [pinia] } })
    await flushPromises()
    expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
    expect(commands.getRepositoryActivity).not.toHaveBeenCalled()
    const published = useMessagesStore(pinia).items.filter(item => item.key === JSON.stringify([INSIGHTS_MESSAGE_IDENTITY, '/repo', 'ipc']))
    expect(published).toHaveLength(1)
    expect(published[0]).toMatchObject({ severity: 'error', text: `ipc: ${INSIGHTS_COPY.failed}`, count: 1 })
    expect(useBackgroundTasksStore(pinia).failures).toMatchObject([
      { kind: 'refresh', repoPath: '/repo', message: `ipc: ${INSIGHTS_COPY.failed}` },
    ])
    wrapper.unmount()
  })

  it.each([
    null, undefined, {}, { state: 'unknown' }, { state: 'ready' },
    { ...activity(), calendar: null },
    { ...activity(), punchCard: [{ weekday: 0, hour: 0 }] },
    { ...activity(), largest: [{ ...commit, additions: 'invalid' }] },
    { ...activity(true), matches: { commits: [{}], hasMore: false } },
    { state: 'unavailable', reason: 'unknown' },
  ])('reports one malformed activity response through its store (%s)', async data => {
    const pinia = createPinia()
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'ok', data })
    const wrapper = mount(GcRepositoryInsights, { props: { repoPath: '/repo' }, global: { plugins: [pinia] } })
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenCalledTimes(1)
    const published = useMessagesStore(pinia).items.filter(item => item.key === JSON.stringify([INSIGHTS_MESSAGE_IDENTITY, '/repo', 'ipc']))
    expect(published).toHaveLength(1)
    expect(published[0]).toMatchObject({ severity: 'error', text: `ipc: ${INSIGHTS_COPY.failed}`, count: 1 })
    expect(useBackgroundTasksStore(pinia).failures).toMatchObject([
      { kind: 'refresh', repoPath: '/repo', message: `ipc: ${INSIGHTS_COPY.failed}` },
    ])
    wrapper.unmount()
  })

  it('preserves a provider 404 during activity as a failure', async () => {
    commands.getRepositoryActivity.mockResolvedValueOnce({ status: 'error', error: {
      code: 'provider_not_found', message: 'Requested item was deleted',
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe('provider_not_found: Requested item was deleted')
    expect(wrapper.find('[data-ui="insights.unavailable"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('No commits in this date range.')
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
    expect(wrapper.findAll('section[aria-label="Commit volume"] svg').length).toBeGreaterThanOrEqual(1)
    expect(wrapper.findAll('section[aria-label="Lines added and deleted"] svg').length).toBe(1)
    expect(wrapper.findAll('section[aria-label="Largest commits"] button').length).toBeGreaterThanOrEqual(1)
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date(today * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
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
    await wrapper.get('section[aria-label="Commit volume"] svg').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenLastCalledWith('/repo', 'snapshot', expect.objectContaining({
      selection: expect.objectContaining({ fromDay: today - (today + 3) % INSIGHTS_WEEKDAYS.length, weekday: null, hour: null }),
    }))
    await wrapper.get('section[aria-label="Lines added and deleted"] svg').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenLastCalledWith('/repo', 'snapshot', expect.objectContaining({
      selection: expect.objectContaining({ fromDay: today - (today + 3) % INSIGHTS_WEEKDAYS.length, weekday: null, hour: null }),
    }))
  })

  it('shows totals, date presets, axes, legends, and commit authors', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.find('.insights-stats').text()).toContain('Total commits1')
    expect(wrapper.find('.insights-stats').text()).toContain('Active days1')
    expect(wrapper.findAll('.insights-stats > div')).toHaveLength(4)
    expect(wrapper.findAll('.insights-legend-square')).toHaveLength(5)
    expect(wrapper.findAll('.insights-legend-dot')).toHaveLength(5)
    expect(wrapper.findAll('.insights-y-axis')).toHaveLength(2)
    expect(wrapper.findAll('.insights-x-axis')).toHaveLength(2)
    expect(wrapper.get('.insights-largest-list').text()).toContain('Author')
    await wrapper.get('.insights-presets button:first-child').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryActivity).toHaveBeenLastCalledWith('/repo', 'snapshot', expect.objectContaining({
      fromDay: today - 29, throughDay: today,
    }))
  })

  it('keeps the previous range visible while a new range waits for activity', async () => {
    const pinia = createPinia()
    const wrapper = mount(GcRepositoryInsights, { props: { repoPath: '/repo' }, global: { plugins: [pinia] } })
    await flushPromises()
    await wrapper.get('.insights-presets button:first-child').trigger('click')
    await flushPromises()
    let resolveRange: (value: unknown) => void = () => {}
    commands.getRepositoryActivity.mockReturnValueOnce(new Promise(resolve => { resolveRange = resolve }))
    await wrapper.get('.insights-presets button:nth-child(2)').trigger('click')
    expect(wrapper.find('[data-ui="insights.loading"]').exists()).toBe(false)
    expect(wrapper.get('.insights-stats').text()).toContain('Total commits1')
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.tasks).toMatchObject([{ kind: 'refresh', repoPath: '/repo' }])
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.findAll('.insights-presets [aria-selected="true"]')).toHaveLength(1)
    resolveRange({ status: 'ok', data: activity() })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
  })

  it('limits largest commits and formats line counts in English', async () => {
    const largest = Array.from({ length: 12 }, (_, index) => ({
      ...commit, sha: index.toString(16).padStart(sha.length, '0'),
      additions: 1_500_000 + index, deletions: 2_000 + index,
    }))
    commands.getRepositoryActivity.mockResolvedValue({ status: 'ok', data: { ...activity(), largest } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.findAll('.insights-largest-list li')).toHaveLength(10)
    expect(wrapper.get('.insights-largest-list').text()).toContain('1,500,000')
    expect(wrapper.get('.insights-largest-list').text()).toContain('2,000')
    await wrapper.get('[data-ui="insights.largest.more"]').trigger('click')
    expect(wrapper.findAll('.insights-largest-list li')).toHaveLength(12)
    await wrapper.get('.insights-largest-list button').trigger('click')
    expect(wrapper.emitted('openCommit')).toEqual([[largest[0]?.sha]])
  })

  it('places deletions below the shared axis and the legend in the heading', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    const churn = wrapper.get('section[aria-label="Lines added and deleted"]')
    expect(churn.get('.insights-frame-heading .insights-churn-legend').text()).toContain('deleted')
    const zero = Number(churn.get('.insights-zero-line').attributes('y1'))
    const additions = churn.findAll('.insights-additions-bar')
    const deletions = churn.findAll('.insights-deletions-bar')
    expect(additions.length).toBeGreaterThan(0)
    expect(deletions.length).toBeGreaterThan(0)
    const added = additions.at(-1)!
    const deleted = deletions.at(-1)!
    expect(Number(added.attributes('y'))).toBeLessThan(zero)
    expect(Number(deleted.attributes('y'))).toBe(zero)
    expect(Number(deleted.attributes('height'))).toBeGreaterThan(0)
  })

  it('uses English grouping for totals, chart axes, and tooltips', async () => {
    commands.getRepositoryActivity.mockResolvedValue({ status: 'ok', data: {
      ...activity(),
      calendar: [{ day: today, commits: 1, additions: 1_500_000, deletions: 2_000 }],
      volume: [{ startDay: today, commits: 1, additions: 1_500_000, deletions: 2_000 }],
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.get('.insights-stats').text()).toContain('1,500,000')
    const churn = wrapper.get('section[aria-label="Lines added and deleted"]')
    expect(churn.get('.insights-y-axis').text()).toContain('1,500,000')
    await churn.get('svg').trigger('mousemove')
    expect(churn.get('.insights-tooltip').text()).toContain('1,500,000')
  })

  it('pairs short calendars with commit times and spans long ranges across the row', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    const row = wrapper.get('.insights-calendar-row')
    const presets = wrapper.findAll('.insights-presets button')
    expect(presets).toHaveLength(INSIGHTS_DATE_PRESETS.length)
    expect(row.classes()).not.toContain('insights-calendar-row--compact')
    for (const preset of presets.slice(0, 2)) {
      await preset.trigger('click')
      await flushPromises()
      expect(row.classes()).toContain('insights-calendar-row--compact')
    }
    for (const preset of presets.slice(2)) {
      await preset.trigger('click')
      await flushPromises()
      expect(row.classes()).not.toContain('insights-calendar-row--compact')
    }
    const firstCompactDay = today - INSIGHTS_CALENDAR_SIDE_BY_SIDE_MAX_WEEKS * INSIGHTS_WEEKDAYS.length + 1
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date(firstCompactDay * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
    await flushPromises()
    expect(row.classes()).toContain('insights-calendar-row--compact')
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date((firstCompactDay - 1) * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
    await flushPromises()
    expect(row.classes()).not.toContain('insights-calendar-row--compact')
  })

  it('aligns the calendar legend with the calendar grid', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    const content = wrapper.get('.insights-calendar-content')
    expect(content.find('.insights-calendar').exists()).toBe(true)
    expect(content.get('.insights-calendar-legend').element.parentElement).toBe(content.element)
    expect(wrapper.get('section[aria-label="Contribution calendar"]').find('.insights-frame-legend').exists()).toBe(false)
  })

  it('places forty active UTC days in contiguous weeks ending with Through', async () => {
    const activeDays = 40
    const calendar = Array.from({ length: activeDays }, (_, index) => ({
      day: today - activeDays + index + 1, commits: 1, additions: 1, deletions: 0,
    }))
    commands.getRepositoryActivity.mockResolvedValue({ status: 'ok', data: { ...activity(), calendar } })
    const wrapper = mountInsights()
    await flushPromises()
    await wrapper.get('[data-ui="insights.from"]').setValue(new Date(calendar[0]!.day * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
    await flushPromises()
    const grid = wrapper.get('.insights-days')
    const cells = grid.findAll('button')
    const coloured = cells.filter(cell => !cell.attributes('class')?.includes('insights-heat-0'))
    const columns = cells.map(cell => Number((cell.element as HTMLElement).style.gridColumn))
    const firstColumn = Math.min(...columns)
    const lastColumn = Math.max(...columns)
    expect(cells).toHaveLength(Number(wrapper.get('.insights-calendar').attributes('style')?.match(/--calendar-columns:\s*(\d+)/)?.[1]) * INSIGHTS_WEEKDAYS.length)
    expect(coloured).toHaveLength(activeDays)
    expect(cells.filter(cell => cell.attributes('aria-hidden') === 'true')).toHaveLength(cells.length - activeDays)
    expect(new Set(columns).size).toBe(lastColumn - firstColumn + 1)
    expect(lastColumn).toBe(Number(wrapper.get('.insights-calendar').attributes('style')?.match(/--calendar-columns:\s*(\d+)/)?.[1]))
    expect(cells.filter(cell => cell.attributes('aria-hidden') !== 'true').at(-1)?.attributes('aria-label'))
      .toContain(new Date(today * INSIGHTS_DAY_MS).toISOString().slice(0, 10))
  })

  it('colours every active day despite one outlier', async () => {
    const calendar = Array.from({ length: 40 }, (_, index) => ({
      day: today - 39 + index, commits: index === 0 ? 7_716 : 1, additions: 0, deletions: 0,
    }))
    commands.getRepositoryActivity.mockResolvedValue({ status: 'ok', data: { ...activity(), calendar } })
    const wrapper = mountInsights()
    await flushPromises()
    const cells = wrapper.findAll('.insights-days button:not(:disabled)')
    expect(cells).toHaveLength(calendar.length)
    expect(cells.filter(cell => cell.classes().includes('insights-heat-0'))).toHaveLength(0)
    expect(new Set(cells.map(cell => cell.classes().find(name => name.startsWith('insights-heat-'))))).toEqual(
      new Set(['insights-heat-1', 'insights-heat-4']),
    )
    expect(wrapper.findAll('.insights-legend-square').map(square => square.classes().find(name => name.startsWith('insights-heat-'))))
      .toEqual(['insights-heat-0', 'insights-heat-1', 'insights-heat-2', 'insights-heat-3', 'insights-heat-4'])
  })

  it('renders one visible punch dot for each non-zero weekday and hour', async () => {
    const punchCard = activity().punchCard.map((cell, index) => ({
      ...cell, commits: [0, INSIGHTS_HOURS + 1, INSIGHTS_HOURS * (INSIGHTS_WEEKDAYS.length - 1) + INSIGHTS_HOURS - 1]
        .includes(index) ? index + 1 : 0,
    }))
    commands.getRepositoryActivity.mockResolvedValue({ status: 'ok', data: { ...activity(), punchCard } })
    const wrapper = mountInsights()
    await flushPromises()
    const dots = wrapper.findAll('.insights-punch-cell:not(:disabled)')
    expect(dots).toHaveLength(3)
    expect(dots.every(dot => Number.parseFloat((dot.element as HTMLElement).style.width) >= 2 * INSIGHTS_PUNCH_MIN_RADIUS)).toBe(true)
    expect(wrapper.findAll('.insights-punch-cell:disabled').every(dot => (dot.element as HTMLElement).style.width === '0px')).toBe(true)
  })

  it('fills missing daily buckets and shows hover values across the full chart width', async () => {
    const wrapper = mountInsights()
    await flushPromises()
    const year = wrapper.findAll('.insights-presets [role="tab"]').find(tab => tab.text() === INSIGHTS_COPY.days(YEAR_DAYS))
    expect(year).toBeDefined()
    await year!.trigger('click')
    await wrapper.get('section[aria-label="Commit volume"] [role="tablist"] [role="tab"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('.insights-volume-bar')).toHaveLength(YEAR_DAYS)
    await wrapper.get('section[aria-label="Commit volume"] svg').trigger('mousemove')
    expect(wrapper.get('section[aria-label="Commit volume"] .insights-tooltip').text()).toContain('1 commits')
  })

  it('keeps 30d calendar cells readable at a wide observed card width', async () => {
    const observers = new Map<Element, ResizeObserverCallback>()
    vi.stubGlobal('ResizeObserver', class {
      constructor(private readonly callback: ResizeObserverCallback) {}
      observe(element: Element): void { observers.set(element, this.callback) }
      disconnect(): void {}
    })
    const wrapper = mountInsights()
    await flushPromises()
    expect(observers.size).toBe(4)
    await wrapper.get('.insights-presets button:first-child').trigger('click')
    await flushPromises()
    const calendar = wrapper.get('.insights-calendar-host').element
    const volume = wrapper.get('section[aria-label="Commit volume"] .insights-plot').element
    observers.get(calendar)?.([{ target: calendar, contentRect: { width: 1200 } } as ResizeObserverEntry], {} as ResizeObserver)
    observers.get(volume)?.([{ target: volume, contentRect: { width: 900 } } as ResizeObserverEntry], {} as ResizeObserver)
    await flushPromises()
    expect(Number(wrapper.get('.insights-calendar').attributes('style')?.match(/--calendar-cell-size:\s*([\d.]+)px/)?.[1])).toBe(INSIGHTS_CALENDAR_MAX_CELL)
    expect(wrapper.findAll('.insights-days button').length % INSIGHTS_WEEKDAYS.length).toBe(0)
    expect(Number((wrapper.get('.insights-days button').element as HTMLElement).style.gridColumn)).toBe(1)
    const labels = wrapper.findAll('.insights-months span').map(label => Number((label.element as HTMLElement).style.gridColumn))
    expect(labels[0]).toBe(1)
    expect(new Set(labels).size).toBe(labels.length)
    expect(wrapper.get('section[aria-label="Commit volume"] svg').attributes('viewBox')).toBe('0 0 900 240')
  })

  it('shows a real empty state without chart paths when the selected range has no activity', async () => {
    commands.getRepositoryActivity.mockResolvedValue({ status: 'ok', data: {
      ...activity(), calendar: [], volume: [], largest: [],
    } })
    const wrapper = mountInsights()
    await flushPromises()
    expect(wrapper.findAll('.insights-chart-empty')).toHaveLength(2)
    expect(wrapper.find('.insights-stats').text()).toContain('Total commits0')
    expect(wrapper.findAll('.insights-volume-bar')).toHaveLength(0)
  })
})
