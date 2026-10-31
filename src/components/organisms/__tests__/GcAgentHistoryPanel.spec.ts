import { enableAutoUnmount, mount, flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import GcAgentHistoryPanel from '@/components/organisms/GcAgentHistoryPanel.vue'
import { AGENT_HISTORY_CHUNK_MAX_BYTES, AGENT_POOL_OBSERVABILITY_REFRESH_MS, AGENT_RUN_COPY, AGENT_RUN_MESSAGE_IDENTITY } from '@/constants/agentRuns'
import { FLOW_COPY } from '@/constants/flows'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useAgentRunsStore } from '@/stores/agentRuns'
import { useMessagesStore } from '@/stores/messages'
import { AGENT_TEST_RUN_ID, agentRun } from '@/tests/support/agentRunFixtures'
import type { ModelPoolObservability } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({ getAgentRunDetail: vi.fn(), getModelPoolObservability: vi.fn(), readAgentArtifactChunk: vi.fn() }))
vi.mock('@/api/agentRuns', () => mocks)
enableAutoUnmount(afterEach)
afterEach(() => { vi.useRealTimers() })

const TAKEN_AT_MS = Date.UTC(2026, 9, 7, 9)
const RESET_AT_MS = Date.UTC(2026, 9, 7, 10)
const POOL_REFRESH_FAILURE = 'Pool refresh failed'
const POOL_RETRY_FAILURE = 'Pool retry failed'
const ACCOUNT_IDS = ['account-one', 'account-two', 'account-three'] as const
const persistedPool: ModelPoolObservability = { available: {
  bindings: ACCOUNT_IDS.map((accountId, index) => ({
    runId: AGENT_TEST_RUN_ID, accountId, generation: index + 1, lane: 'subscriptionCli',
    vendor: 'anthropic', model: 'claude', version: '1',
    takenAtMs: TAKEN_AT_MS + index, releasedAtMs: index < 2 ? TAKEN_AT_MS + index + 1 : null,
    limitSignal: index < 2 ? {
      kind: index === 0 ? 'rate' : 'spendCap',
      source: 'vendor_limit', reset: { stated: { atMs: RESET_AT_MS } },
    } : null,
    limitOutcome: index < 2 ? 'requeued' : null,
  })),
  accounts: ACCOUNT_IDS.map((accountId, index) => ({
    accountId, windowStartMs: TAKEN_AT_MS, leaseCount: 1,
    rateFailures: index === 0 ? 1 : 0, spendCapFailures: index === 1 ? 1 : 0,
    quotaFailures: 0, unknownFailures: 0, observedResetAtMs: index < 2 ? RESET_AT_MS : null,
  })),
  capacity: [
    { observedAtMs: TAKEN_AT_MS + 2, eligibleSlots: 1, coolingSlots: 2 },
    { observedAtMs: TAKEN_AT_MS, eligibleSlots: 3, coolingSlots: 0 },
  ],
} }

beforeEach(() => {
  setActivePinia(createPinia())
  mocks.getAgentRunDetail.mockReset()
  mocks.getModelPoolObservability.mockReset()
  mocks.readAgentArtifactChunk.mockReset()
  mocks.getModelPoolObservability.mockResolvedValue('unavailable')
  mocks.getAgentRunDetail.mockResolvedValue({
    run: agentRun({ disposition: 'removed' }),
    worktreeAvailability: 'removed',
    steps: [{ runId: AGENT_TEST_RUN_ID, sequence: 1, eventSequence: 1, attempt: 0, revision: 0,
      runState: 'completed', kind: 'admission', state: 'succeeded', startedAtMs: 1, finishedAtMs: 1, failure: null }],
    artifacts: [], nextStepSequence: null, nextArtifactId: null,
  })
})

describe('GcAgentHistoryPanel', () => {
  it('keeps loaded history and its cursor available when a later page fails', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun(), worktreeAvailability: 'none',
      steps: [{ runId: AGENT_TEST_RUN_ID, sequence: 1, eventSequence: 1, attempt: 0, revision: 0,
        runState: 'running', kind: 'admission', state: 'succeeded', startedAtMs: 1, finishedAtMs: 1, failure: null }],
      artifacts: [], nextStepSequence: 1, nextArtifactId: null,
    }).mockRejectedValueOnce(new Error('History page failed'))
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.severity === 'warning')).toHaveLength(0)
    await wrapper.get('[data-ui="agent-history.ready"] button').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain('admission')
    expect(wrapper.find('[data-ui="agent-history.error"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-history.ready"] button').text()).toBe(AGENT_RUN_COPY.moreHistory)
    expect(mocks.getAgentRunDetail).toHaveBeenLastCalledWith(AGENT_TEST_RUN_ID, 1, null)
  })

  it('shows_requeues_and_pool_capacity_after_restart', async () => {
    mocks.getModelPoolObservability.mockResolvedValue(persistedPool)
    const first = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    first.unmount()
    const reopened = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(2)
    expect(mocks.getModelPoolObservability).toHaveBeenCalledWith(AGENT_TEST_RUN_ID)
    expect(reopened.get('[data-ui="agent-history.ready"]').text()).toContain(AGENT_TEST_RUN_ID)
    expect(reopened.findAll('[data-ui="agent-history.pool-bindings"] li')).toHaveLength(3)
    expect(reopened.get('[data-ui="agent-history.pool-bindings"]').text()).toContain('claude')
    expect(reopened.get('[data-ui="agent-history.pool-bindings"]').text()).toContain(AGENT_RUN_COPY.poolLanes.subscriptionCli)
    expect(reopened.get('[data-ui="agent-history.pool-limit.1"]').text()).toContain(AGENT_RUN_COPY.poolLimitKinds.rate)
    expect(reopened.get('[data-ui="agent-history.pool-limit.2"]').text()).toContain(AGENT_RUN_COPY.poolLimitKinds.spendCap)
    expect(reopened.get('[data-ui="agent-history.pool-limit.1"]').text()).toContain(AGENT_RUN_COPY.poolLimitOutcomes.requeued)
    expect(reopened.get('[data-ui="agent-history.pool-limit.2"]').text()).toContain(AGENT_RUN_COPY.poolLimitOutcomes.requeued)
    expect(reopened.get('[data-ui="agent-history.pool-limit.1"]').text()).toContain('vendor_limit')
    expect(reopened.get('[data-ui="agent-history.pool-limit.1"]').text()).toContain(new Date(RESET_AT_MS).toLocaleString('en'))
    expect(reopened.findAll('[data-ui^="agent-history.pool-limit."]')).toHaveLength(2)
    const accounts = reopened.findAll('[data-ui="agent-history.pool-accounts"] li')
    expect(accounts).toHaveLength(3)
    expect(accounts[0].text()).toContain(ACCOUNT_IDS[0])
    expect(accounts[0].text()).toContain(`${AGENT_RUN_COPY.poolLeases}: 1`)
    expect(accounts[0].text()).not.toContain(`${AGENT_RUN_COPY.poolRateFailures}: 1`)
    expect(accounts[1].text()).not.toContain(`${AGENT_RUN_COPY.poolSpendCapFailures}: 1`)
    expect(accounts[0].text()).toContain(new Date(RESET_AT_MS).toLocaleString('en'))
    const samples = reopened.findAll('[data-ui="agent-history.pool-capacity"] li')
    expect(samples).toHaveLength(2)
    expect(samples[0].text()).toContain(`${AGENT_RUN_COPY.poolEligible}: 3`)
    expect(samples[1].text()).toContain(`${AGENT_RUN_COPY.poolCooling}: 2`)
  })

  it('emits the account of the latest binding for the run', async () => {
    mocks.getModelPoolObservability.mockResolvedValue(persistedPool)
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    const emitted = wrapper.emitted('account') ?? []
    expect(ACCOUNT_IDS.length).toBeGreaterThan(1)
    expect(wrapper.findAll('[data-ui="agent-history.pool-bindings"] li')).toHaveLength(ACCOUNT_IDS.length)
    expect(emitted.at(-1)).toEqual([{ runId: AGENT_TEST_RUN_ID, binding: persistedPool.available.bindings.at(-1) }])
  })

  it('emits no account when the pool is unavailable', async () => {
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(mocks.getModelPoolObservability).toHaveBeenCalled()
    expect(wrapper.emitted('account')?.at(-1)).toEqual([{ runId: AGENT_TEST_RUN_ID, binding: null }])
  })

  it('records a completed run limit without claiming a requeue', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun({ state: 'completed' }), worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
    })
    mocks.getModelPoolObservability.mockResolvedValueOnce({ available: {
      ...persistedPool.available, bindings: [{ ...persistedPool.available.bindings[0], limitOutcome: null }],
    } })
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    const limit = wrapper.get('[data-ui="agent-history.pool-bindings"] li').text()
    expect(limit).toContain(AGENT_RUN_COPY.poolLimitRecorded)
    expect(limit).not.toContain(AGENT_RUN_COPY.poolLimitOutcomes.requeued)
    expect(wrapper.findAll('[data-ui="agent-history.pool-bindings"] li')).toHaveLength(1)
  })

  it('distinguishes a waiting limit from an actual requeue after restart', async () => {
    mocks.getModelPoolObservability.mockResolvedValue({ available: {
      ...persistedPool.available,
      bindings: persistedPool.available.bindings.map((binding, index) =>
        index === 1 ? { ...binding, limitOutcome: 'waitingForAccount' } : binding),
    } })
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    const requeued = wrapper.get('[data-ui="agent-history.pool-limit.1"]').text()
    const waiting = wrapper.get('[data-ui="agent-history.pool-limit.2"]').text()
    expect(requeued).toContain(AGENT_RUN_COPY.poolLimitOutcomes.requeued)
    expect(requeued).toContain(AGENT_RUN_COPY.poolLimitKinds.rate)
    expect(waiting).toContain(AGENT_RUN_COPY.poolLimitOutcomes.waitingForAccount)
    expect(waiting).toContain(AGENT_RUN_COPY.poolLimitKinds.spendCap)
    expect(waiting).not.toContain(AGENT_RUN_COPY.poolLimitOutcomes.requeued)
  })

  it('refreshes pool-wide activity while the selected run is unchanged', async () => {
    vi.useFakeTimers()
    const changedPool: ModelPoolObservability = { available: {
      ...persistedPool.available,
      accounts: persistedPool.available.accounts.map((account, index) =>
        index === 0 ? { ...account, leaseCount: 4 } : account),
      capacity: [
        { observedAtMs: TAKEN_AT_MS + 3, eligibleSlots: 4, coolingSlots: 0 },
        ...persistedPool.available.capacity,
      ],
    } }
    let resolveRefresh: (value: ModelPoolObservability) => void = () => { throw new Error('pool refresh missing') }
    mocks.getModelPoolObservability.mockResolvedValueOnce(persistedPool)
      .mockImplementationOnce(() => new Promise<ModelPoolObservability>(resolve => { resolveRefresh = resolve }))
      .mockResolvedValueOnce('unavailable')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.pool-accounts"]').text()).toContain(`${AGENT_RUN_COPY.poolLeases}: 1`)
    await vi.advanceTimersByTimeAsync(AGENT_POOL_OBSERVABILITY_REFRESH_MS)
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(2)
    expect(mocks.getAgentRunDetail).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="agent-history.pool-ready"]').text()).toContain(`${AGENT_RUN_COPY.poolLeases}: 1`)
    await vi.advanceTimersByTimeAsync(AGENT_POOL_OBSERVABILITY_REFRESH_MS)
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(2)
    resolveRefresh(changedPool)
    await flushPromises()
    expect(wrapper.findAll('[data-ui="agent-history.pool-accounts"] li')[0].text()).toContain(`${AGENT_RUN_COPY.poolLeases}: 4`)
    expect(wrapper.findAll('[data-ui="agent-history.pool-capacity"] li')[2].text()).toContain(`${AGENT_RUN_COPY.poolEligible}: 4`)
    await vi.advanceTimersByTimeAsync(AGENT_POOL_OBSERVABILITY_REFRESH_MS)
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.pool-unavailable"]').text()).not.toContain(AGENT_RUN_COPY.poolUnavailable)
    expect(wrapper.find('[data-ui="agent-history.pool-ready"]').exists()).toBe(false)
    wrapper.unmount()
    await vi.advanceTimersByTimeAsync(AGENT_POOL_OBSERVABILITY_REFRESH_MS)
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(3)
  })

  it('keeps run history visible when pool history is unavailable and retries the pool read', async () => {
    mocks.getModelPoolObservability.mockRejectedValueOnce(new Error('private backend detail'))
      .mockResolvedValueOnce(persistedPool)
    const tasks = useBackgroundTasksStore()
    const loadModelPool = vi.spyOn(useAgentRunsStore(), 'loadModelPool')
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    const messages = useMessagesStore()
    expect(wrapper.get('[data-ui="agent-history.steps"]').text()).toContain('admission')
    expect(wrapper.get('[data-ui="agent-history.pool-unavailable"]').text()).not.toContain(AGENT_RUN_COPY.poolUnavailable)
    expect(wrapper.text()).not.toContain('private backend detail')
    expect(tasks.failures.filter(failure => failure.subject === AGENT_RUN_COPY.poolLoading)).toHaveLength(1)
    expect(tasks.failures.find(failure => failure.subject === AGENT_RUN_COPY.poolLoading)?.message).toBe('private backend detail')
    expect(loadModelPool).toHaveBeenCalledOnce()
    expect(messages.items.filter(item => item.severity === 'error')).toEqual([expect.objectContaining({
      key: AGENT_RUN_MESSAGE_IDENTITY.pool(AGENT_TEST_RUN_ID),
      identity: { kind: 'agent-run', subject: AGENT_RUN_MESSAGE_IDENTITY.pool(AGENT_TEST_RUN_ID) },
      text: 'private backend detail', count: 1,
    })])
    expect(messages.items.find(item => item.text === 'private backend detail')?.action).toBeDefined()
    expect(wrapper.find('[data-ui="agent-history.pool-unavailable"] button').exists()).toBe(false)
    await messages.items.find(item => item.text === 'private backend detail')?.action?.run()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.pool-ready"]').text()).toContain(ACCOUNT_IDS[0])
    const poolTaskIds = begin.mock.calls.flatMap(([start], index) =>
      start.subject === AGENT_RUN_COPY.poolLoading ? [begin.mock.results[index]?.value as number] : [])
    expect(poolTaskIds).toHaveLength(2)
    expect(settle).toHaveBeenCalledWith(poolTaskIds[1])
  })

  it('reports a periodic pool refresh failure through Background jobs and Messages', async () => {
    vi.useFakeTimers()
    mocks.getModelPoolObservability.mockResolvedValueOnce(persistedPool)
      .mockRejectedValueOnce(new Error(POOL_REFRESH_FAILURE))
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-history.pool-ready"]').exists()).toBe(true)
    await vi.advanceTimersByTimeAsync(AGENT_POOL_OBSERVABILITY_REFRESH_MS)
    await flushPromises()
    expect(begin.mock.calls.filter(([start]) => start.subject === AGENT_RUN_COPY.poolLoading)).toHaveLength(2)
    expect(tasks.tasks.filter(task => task.subject === AGENT_RUN_COPY.poolLoading)).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.message === POOL_REFRESH_FAILURE)).toHaveLength(1)
    expect(useMessagesStore().items.filter(item => item.text === POOL_REFRESH_FAILURE)).toHaveLength(1)
    expect(wrapper.find('[data-ui="agent-history.pool-ready"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="agent-history.pool-unavailable"]').exists()).toBe(true)
  })

  it('starts and settles a retry while a periodic pool refresh never settles', async () => {
    vi.useFakeTimers()
    mocks.getModelPoolObservability.mockRejectedValueOnce(new Error(POOL_RETRY_FAILURE))
      .mockImplementationOnce(() => new Promise<ModelPoolObservability>(() => {}))
      .mockResolvedValueOnce(persistedPool)
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const abandon = vi.spyOn(tasks, 'abandon')
    const settle = vi.spyOn(tasks, 'settle')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    const message = useMessagesStore().items.find(item => item.text === POOL_RETRY_FAILURE)
    expect(message?.action?.disabled?.()).toBe(false)
    await vi.advanceTimersByTimeAsync(AGENT_POOL_OBSERVABILITY_REFRESH_MS)
    const refreshTask = tasks.tasks.find(task => task.subject === AGENT_RUN_COPY.poolLoading)
    expect(refreshTask).toBeDefined()
    expect(message?.action?.disabled?.()).toBe(false)
    void message?.action?.run()
    expect(tasks.tasks.filter(task => task.subject === AGENT_RUN_COPY.poolLoading)).toHaveLength(1)
    await flushPromises()
    const poolStarts = begin.mock.calls.flatMap(([start], index) =>
      start.subject === AGENT_RUN_COPY.poolLoading ? [begin.mock.results[index]?.value as number] : [])
    expect(poolStarts).toHaveLength(3)
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(3)
    expect(abandon).toHaveBeenCalledWith(refreshTask?.id)
    expect(settle).toHaveBeenCalledWith(poolStarts[2])
    expect(tasks.tasks.filter(task => task.subject === AGENT_RUN_COPY.poolLoading)).toHaveLength(0)
    expect(wrapper.get('[data-ui="agent-history.pool-ready"]').text()).toContain(ACCOUNT_IDS[0])
  })

  it('starts a Background job from message retry and disables that retry on unmount', async () => {
    mocks.getModelPoolObservability.mockRejectedValueOnce(new Error(POOL_RETRY_FAILURE))
      .mockImplementationOnce(() => new Promise<ModelPoolObservability>(() => {}))
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    const message = useMessagesStore().items.find(item => item.text === POOL_RETRY_FAILURE)
    expect(message?.action?.disabled?.()).toBe(false)
    await message?.action?.run()
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(2)
    expect(begin.mock.calls.filter(([start]) => start.subject === AGENT_RUN_COPY.poolLoading)).toHaveLength(2)
    expect(tasks.tasks.filter(task => task.subject === AGENT_RUN_COPY.poolLoading)).toHaveLength(1)
    wrapper.unmount()
    expect(message?.action?.disabled?.()).toBe(true)
    await message?.action?.run()
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(2)
    expect(tasks.tasks.filter(task => task.subject === AGENT_RUN_COPY.poolLoading)).toHaveLength(0)
  })

  it('abandons the current pool task when the run revision changes and on unmount', async () => {
    let finish!: (value: ModelPoolObservability) => void
    mocks.getModelPoolObservability.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
      .mockImplementationOnce(() => new Promise<ModelPoolObservability>(() => {}))
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const abandon = vi.spyOn(tasks, 'abandon')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    const poolStarts = begin.mock.calls.filter(([start]) => start.subject === AGENT_RUN_COPY.poolLoading)
    expect(poolStarts).toHaveLength(1)
    const originalTask = tasks.tasks.find(item => item.subject === AGENT_RUN_COPY.poolLoading)
    await wrapper.setProps({ revision: 1 })
    expect(abandon).toHaveBeenCalledWith(originalTask?.id)
    const activePoolTask = tasks.tasks.find(item => item.subject === AGENT_RUN_COPY.poolLoading)
    expect(activePoolTask).toBeDefined()
    wrapper.unmount()
    expect(abandon).toHaveBeenCalledWith(activePoolTask?.id)
    finish(persistedPool)
    await flushPromises()
  })

  it('ignores a stale pool result after the run revision changes', async () => {
    let resolveOld: (value: ModelPoolObservability) => void = () => { throw new Error('pool request missing') }
    mocks.getModelPoolObservability.mockImplementationOnce(() => new Promise<ModelPoolObservability>(resolve => { resolveOld = resolve }))
      .mockResolvedValueOnce(persistedPool)
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await wrapper.setProps({ revision: 1 })
    await flushPromises()
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(1)
    resolveOld('unavailable')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.pool-ready"]').text()).toContain(ACCOUNT_IDS[2])
  })

  it('coalesces a revision burst into one trailing history load with the final denial count', async () => {
    let resolveHistory!: (value: unknown) => void
    let resolveTrailing!: (value: unknown) => void
    let resolvePool!: (value: ModelPoolObservability) => void
    const history = (count: number) => ({
      run: agentRun({ revision: count }), worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [{ host: 'blocked.example.test', port: 443, reason: 'hostNotAllowed',
        count, firstSeenAtMs: 1, lastSeenAtMs: count }], egressDenialOverflow: 0,
    })
    mocks.getAgentRunDetail.mockImplementationOnce(() => new Promise(resolve => { resolveHistory = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { resolveTrailing = resolve }))
    mocks.getModelPoolObservability.mockImplementationOnce(() => new Promise<ModelPoolObservability>(resolve => { resolvePool = resolve }))
      .mockResolvedValueOnce('unavailable')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    for (const revision of [1, 2, 3, 4]) await wrapper.setProps({ revision })
    expect(mocks.getAgentRunDetail).toHaveBeenCalledTimes(1)
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(1)
    resolveHistory(history(1))
    resolvePool('unavailable')
    await flushPromises()
    expect(mocks.getAgentRunDetail).toHaveBeenCalledTimes(2)
    expect(mocks.getModelPoolObservability).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-ui="agent-history.ready"]').exists()).toBe(false)
    resolveTrailing(history(4))
    await flushPromises()
    const stateEvents = wrapper.emitted('state')
    expect(stateEvents).toBeDefined()
    expect(stateEvents?.length).toBeGreaterThan(0)
    expect(stateEvents?.at(-1)?.[0]).toMatchObject({
      phase: 'ready', detail: { egressDenials: [{ count: 4 }] },
    })
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain(AGENT_TEST_RUN_ID)
  })

  it('tracks one history load until it settles without inline progress', async () => {
    let finish!: (value: unknown) => void
    const detail = { run: agentRun(), worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null }
    mocks.getAgentRunDetail.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    expect(begin.mock.calls.filter(([start]) => start.subject === AGENT_RUN_COPY.historyLoading)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(AGENT_RUN_COPY.historyLoading)
    const task = tasks.tasks.find(item => item.subject === AGENT_RUN_COPY.historyLoading)
    finish(detail)
    await flushPromises()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it('records a failed history load in Background tasks', async () => {
    mocks.getAgentRunDetail.mockRejectedValueOnce(new Error('History load failed'))
    const tasks = useBackgroundTasksStore()
    const load = vi.spyOn(useAgentRunsStore(), 'loadRunHistory')
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(load).toHaveBeenCalledOnce()
    expect(wrapper.get('[data-ui="agent-history.error"]').text()).not.toContain(AGENT_RUN_COPY.historyFailed)
    expect(tasks.failures.filter(failure => failure.subject === AGENT_RUN_COPY.historyLoading)).toHaveLength(1)
    expect(tasks.failures.find(failure => failure.subject === AGENT_RUN_COPY.historyLoading)?.message).toBe('History load failed')
    const failures = useMessagesStore().items.filter(item => item.text === 'History load failed')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="agent-history.error"] button').exists()).toBe(false)
    expect(failures[0]?.action).toBeDefined()
  })

  it('renders durable steps for a removed worktree', async () => {
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.steps"]').text()).toContain('admission')
    expect(wrapper.find('[data-ui="agent-history.worktree-removed"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === AGENT_RUN_COPY.worktreeRemoved)).toEqual([
      expect.objectContaining({ key: AGENT_RUN_MESSAGE_IDENTITY.worktree(AGENT_TEST_RUN_ID), count: 1 }),
    ])
    expect(mocks.getAgentRunDetail).toHaveBeenCalledWith(AGENT_TEST_RUN_ID, null, null)
  })

  it('renders a typed unavailable state when the run is missing', async () => {
    mocks.getAgentRunDetail.mockRejectedValueOnce({ ipcError: { code: 'agent_run_not_found' } })
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.panel"]').text()).not.toContain(AGENT_RUN_COPY.historyUnavailable)
    expect(wrapper.get('[data-ui="agent-history.pool-unavailable"]').text()).not.toContain(AGENT_RUN_COPY.poolUnavailable)
    expect(wrapper.find('[data-ui="agent-history.steps"]').exists()).toBe(false)
    const failures = useMessagesStore().items.filter(item => item.text === FLOW_COPY.runUnavailable)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })

  it('renders a typed missing worktree state with retained history', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun(), worktreeAvailability: 'missing', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
    })
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-history.worktree-missing"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === AGENT_RUN_COPY.worktreeMissing)).toBe(true)
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain(AGENT_TEST_RUN_ID)
  })

  it('shows artifact digest and a typed download failure', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun(), worktreeAvailability: 'none', steps: [],
      artifacts: [{ id: 'a'.repeat(32), runId: AGENT_TEST_RUN_ID, stepSequence: null,
        kind: 'log', sha256Hex: 'b'.repeat(64), sizeBytes: 4, createdAtMs: 1, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null,
    })
    mocks.readAgentArtifactChunk.mockRejectedValueOnce(new Error('digest mismatch'))
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.artifacts"]').text()).toContain('b'.repeat(64))
    await wrapper.get('[data-ui="agent-history.artifacts"] button').trigger('click')
    await flushPromises()
    expect(mocks.readAgentArtifactChunk).toHaveBeenCalledWith('a'.repeat(32), 0, AGENT_HISTORY_CHUNK_MAX_BYTES)
    expect(useMessagesStore().items.filter(item => item.text === AGENT_RUN_COPY.downloadFailed)).toHaveLength(1)
  })
})
