import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest'

import GcAgentsView from '@/components/views/GcAgentsView.vue'
import { AGENT_BUS_COPY } from '@/constants/agentBus'
import { AGENT_RUN_COPY } from '@/constants/agentRuns'
import { useRepositoryStore } from '@/stores/repository'
import { AGENT_TEST_REPOSITORY, agentOwners, agentReplay, agentRun } from '@/tests/support/agentRunFixtures'

const mocks = vi.hoisted(() => ({
  listAgentRuns: vi.fn(), getAgentRun: vi.fn(), getAgentRunReplay: vi.fn(),
  listAgentWorktreeOwners: vi.fn(), subscribeAgentRuns: vi.fn(),
  pauseAgentRun: vi.fn(), resumeAgentRun: vi.fn(), cancelAgentRun: vi.fn(),
}))

vi.mock('@/api/agentRuns', () => ({ ...mocks, AgentRunApiError: class extends Error {} }))

enableAutoUnmount(afterEach)
beforeEach(() => {
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listAgentRuns.mockResolvedValue({ rows: [agentRun()], nextCursor: null })
  mocks.getAgentRunReplay.mockResolvedValue(agentReplay())
  mocks.listAgentWorktreeOwners.mockResolvedValue(agentOwners())
  mocks.subscribeAgentRuns.mockResolvedValue(vi.fn())
  mocks.pauseAgentRun.mockResolvedValue(agentRun({ state: 'paused', revision: 5 }))
  mocks.resumeAgentRun.mockResolvedValue(agentRun({ state: 'running', revision: 6 }))
  mocks.cancelAgentRun.mockResolvedValue(agentRun({ state: 'cancelled', revision: 7 }))
})

function mountView(path: string | null = AGENT_TEST_REPOSITORY) {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.repoPath = path
  const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
  return { wrapper, repository }
}

describe('GcAgentsView', () => {
  it('passes the current revision to pause, resume and cancel IPC actions', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.findAll('[data-run-id]')).toHaveLength(1)
    await wrapper.get('[data-run-id] button:first-child').trigger('click')
    await flushPromises()
    expect(mocks.pauseAgentRun).toHaveBeenCalledWith(agentRun().runId, 4)
    await wrapper.get('[data-run-id] button:first-child').trigger('click')
    await flushPromises()
    expect(mocks.resumeAgentRun).toHaveBeenCalledWith(agentRun().runId, 5)
    await wrapper.get('[data-run-id] button:last-child').trigger('click')
    await flushPromises()
    expect(mocks.cancelAgentRun).toHaveBeenCalledWith(agentRun().runId, 6)
  })

  it('renders a typed unavailable state for a missing repository', async () => {
    const { wrapper } = mountView(null)
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).toContain(AGENT_RUN_COPY.unavailable)
    expect(wrapper.get('[data-ui="agent-bus.unavailable"]').text()).toContain(AGENT_BUS_COPY.unavailable)
    expect(mocks.listAgentRuns).not.toHaveBeenCalled()
  })

  it('renders the backend repository-unavailable outcome without loading runs', async () => {
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'repositoryUnavailable', value: { repositoryPath: AGENT_TEST_REPOSITORY } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).toContain(AGENT_RUN_COPY.unavailable)
    expect(mocks.listAgentRuns).not.toHaveBeenCalled()
  })

  it('renders the empty state when the run list is empty', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [], nextCursor: null })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.empty"]').text()).toContain(AGENT_RUN_COPY.empty)
    expect(wrapper.findAll('[data-run-id]')).toHaveLength(0)
  })

  it('shows unavailable worktree ownership without losing the run list', async () => {
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'available', value: { rows: [{
      worktree: { path: '/work/missing', branchName: null, headOid: null, locked: false, lockReason: null, prunable: false },
      owner: null, availability: 'unavailable',
    }] } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.findAll('[data-run-id]')).toHaveLength(1)
    expect(wrapper.get('[data-ui="agent-runs.worktrees"]').text()).toContain(AGENT_RUN_COPY.worktreeUnavailable)
  })
})
