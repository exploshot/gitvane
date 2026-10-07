import { mount, flushPromises } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import GcAgentHistoryPanel from '@/components/organisms/GcAgentHistoryPanel.vue'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { AGENT_HISTORY_CHUNK_MAX_BYTES, AGENT_RUN_COPY } from '@/constants/agentRuns'
import { AGENT_TEST_RUN_ID, agentRun } from '@/tests/support/agentRunFixtures'

const mocks = vi.hoisted(() => ({ getAgentRunDetail: vi.fn(), readAgentArtifactChunk: vi.fn() }))
vi.mock('@/api/agentRuns', () => mocks)

beforeEach(() => {
  setActivePinia(createPinia())
  mocks.getAgentRunDetail.mockReset()
  mocks.readAgentArtifactChunk.mockReset()
  mocks.getAgentRunDetail.mockResolvedValue({
    run: agentRun({ disposition: 'removed' }),
    worktreeAvailability: 'removed',
    steps: [{ runId: AGENT_TEST_RUN_ID, sequence: 1, eventSequence: 1, attempt: 0, revision: 0,
      runState: 'completed', kind: 'admission', state: 'succeeded', startedAtMs: 1, finishedAtMs: 1, failure: null }],
    artifacts: [], nextStepSequence: null, nextArtifactId: null,
  })
})

describe('GcAgentHistoryPanel', () => {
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
