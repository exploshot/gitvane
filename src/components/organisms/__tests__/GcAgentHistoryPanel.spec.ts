import { mount, flushPromises } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcAgentHistoryPanel from '@/components/organisms/GcAgentHistoryPanel.vue'
import { AGENT_HISTORY_CHUNK_MAX_BYTES, AGENT_RUN_COPY } from '@/constants/agentRuns'
import { AGENT_TEST_RUN_ID, agentRun } from '@/tests/support/agentRunFixtures'
import type { ModelPoolObservability } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({ getAgentRunDetail: vi.fn(), getModelPoolObservability: vi.fn(), readAgentArtifactChunk: vi.fn() }))
vi.mock('@/api/agentRuns', () => mocks)

const TAKEN_AT_MS = Date.UTC(2026, 9, 7, 9)
const RESET_AT_MS = Date.UTC(2026, 9, 7, 10)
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
    expect(reopened.get('[data-ui="agent-history.pool-requeue.1"]').text()).toContain(AGENT_RUN_COPY.poolLimitKinds.rate)
    expect(reopened.get('[data-ui="agent-history.pool-requeue.2"]').text()).toContain(AGENT_RUN_COPY.poolLimitKinds.spendCap)
    expect(reopened.get('[data-ui="agent-history.pool-requeue.1"]').text()).toContain('vendor_limit')
    expect(reopened.get('[data-ui="agent-history.pool-requeue.1"]').text()).toContain(new Date(RESET_AT_MS).toLocaleString('en'))
    expect(reopened.findAll('[data-ui^="agent-history.pool-requeue."]')).toHaveLength(2)
    const accounts = reopened.findAll('[data-ui="agent-history.pool-accounts"] li')
    expect(accounts).toHaveLength(3)
    expect(accounts[0].text()).toContain(ACCOUNT_IDS[0])
    expect(accounts[0].text()).toContain(`${AGENT_RUN_COPY.poolLeases}: 1`)
    expect(accounts[0].text()).toContain(`${AGENT_RUN_COPY.poolRateFailures}: 1`)
    expect(accounts[1].text()).toContain(`${AGENT_RUN_COPY.poolSpendCapFailures}: 1`)
    expect(accounts[0].text()).toContain(new Date(RESET_AT_MS).toLocaleString('en'))
    const samples = reopened.findAll('[data-ui="agent-history.pool-capacity"] li')
    expect(samples).toHaveLength(2)
    expect(samples[0].text()).toContain(`${AGENT_RUN_COPY.poolEligible}: 3`)
    expect(samples[1].text()).toContain(`${AGENT_RUN_COPY.poolCooling}: 2`)
  })

  it('keeps run history visible when pool history is unavailable and retries the pool read', async () => {
    mocks.getModelPoolObservability.mockRejectedValueOnce(new Error('private backend detail'))
      .mockResolvedValueOnce(persistedPool)
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.steps"]').text()).toContain('admission')
    expect(wrapper.get('[data-ui="agent-history.pool-unavailable"]').text()).toContain(AGENT_RUN_COPY.poolUnavailable)
    expect(wrapper.text()).not.toContain('private backend detail')
    await wrapper.get('[data-ui="agent-history.pool-unavailable"] button').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.pool-ready"]').text()).toContain(ACCOUNT_IDS[0])
  })

  it('ignores a stale pool result after the run revision changes', async () => {
    let resolveOld: (value: ModelPoolObservability) => void = () => { throw new Error('pool request missing') }
    mocks.getModelPoolObservability.mockImplementationOnce(() => new Promise<ModelPoolObservability>(resolve => { resolveOld = resolve }))
      .mockResolvedValueOnce(persistedPool)
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await wrapper.setProps({ revision: 1 })
    await flushPromises()
    resolveOld('unavailable')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.pool-ready"]').text()).toContain(ACCOUNT_IDS[2])
  })

  it('renders durable steps for a removed worktree', async () => {
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.steps"]').text()).toContain('admission')
    expect(wrapper.get('[data-ui="agent-history.worktree-removed"]').text()).toBe(AGENT_RUN_COPY.worktreeRemoved)
    expect(mocks.getAgentRunDetail).toHaveBeenCalledWith(AGENT_TEST_RUN_ID, null, null)
  })

  it('renders a typed unavailable state when the run is missing', async () => {
    mocks.getAgentRunDetail.mockRejectedValueOnce({ ipcError: { code: 'agent_run_not_found' } })
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.panel"]').text()).toContain(AGENT_RUN_COPY.historyUnavailable)
    expect(wrapper.get('[data-ui="agent-history.pool-unavailable"]').text()).toContain(AGENT_RUN_COPY.poolUnavailable)
    expect(wrapper.find('[data-ui="agent-history.steps"]').exists()).toBe(false)
  })

  it('renders a typed missing worktree state with retained history', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun(), worktreeAvailability: 'missing', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
    })
    const wrapper = mount(GcAgentHistoryPanel, { props: { runId: AGENT_TEST_RUN_ID, revision: 0 } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.worktree-missing"]').text()).toBe(AGENT_RUN_COPY.worktreeMissing)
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
    expect(wrapper.get('[data-ui="agent-history.download-error"]').text()).toBe(AGENT_RUN_COPY.downloadFailed)
  })
})
