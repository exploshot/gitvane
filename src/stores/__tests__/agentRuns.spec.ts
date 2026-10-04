import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { AGENT_TEST_REPOSITORY, agentEvent, agentOwners, agentReplay, agentRun } from '@/tests/support/agentRunFixtures'
import { useAgentRunsStore } from '@/stores/agentRuns'

const mocks = vi.hoisted(() => ({
  listAgentRuns: vi.fn(), getAgentRun: vi.fn(), getAgentRunReplay: vi.fn(),
  listAgentWorktreeOwners: vi.fn(), subscribeAgentRuns: vi.fn(),
  pauseAgentRun: vi.fn(), resumeAgentRun: vi.fn(), cancelAgentRun: vi.fn(),
}))

vi.mock('@/api/agentRuns', () => ({ ...mocks, AgentRunApiError: class extends Error {} }))

beforeEach(() => {
  setActivePinia(createPinia())
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listAgentRuns.mockResolvedValue({ rows: [agentRun()], nextCursor: null })
  mocks.getAgentRun.mockResolvedValue(agentRun())
  mocks.getAgentRunReplay.mockResolvedValue(agentReplay())
  mocks.listAgentWorktreeOwners.mockResolvedValue(agentOwners())
  mocks.subscribeAgentRuns.mockResolvedValue(vi.fn())
})

describe('agent runs store', () => {
  it('replays from the last applied sequence on reconnect', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('ready')
    const subscription = mocks.subscribeAgentRuns.mock.calls[0]
    expect(subscription).toHaveLength(5)
    const receive = subscription[2] as (event: ReturnType<typeof agentEvent>) => void
    const reconnect = subscription[4] as () => Promise<number>
    receive(agentEvent({ sequence: 1 }))
    await flushPromises()
    expect(store.lastSequence).toBe(1)
    mocks.getAgentRunReplay.mockResolvedValueOnce(agentReplay({ events: [agentEvent({ sequence: 2, state: 'running', revision: 6 })], nextSequence: 2 }))
    expect(await reconnect()).toBe(2)
    expect(mocks.getAgentRunReplay).toHaveBeenLastCalledWith(AGENT_TEST_REPOSITORY, 1)
    expect(store.runs[agentRun().runId].revision).toBe(6)
  })

  it('refetches authoritative rows when replay reports a gap', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.runs[agentRun().runId]).toBeDefined()
    const subscription = mocks.subscribeAgentRuns.mock.calls[0]
    expect(subscription).toHaveLength(5)
    const receive = subscription[2] as (event: ReturnType<typeof agentEvent>) => void
    const reconnect = subscription[4] as () => Promise<number>
    receive(agentEvent({ sequence: 1 }))
    await flushPromises()
    expect(store.lastSequence).toBe(1)
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ state: 'completed', revision: 9 })], nextCursor: null })
    mocks.getAgentRunReplay.mockResolvedValueOnce(agentReplay({ events: [agentEvent({ sequence: 3 })], nextSequence: 3, gapAfterSequence: 1 }))
    expect(await reconnect()).toBe(3)
    expect(mocks.getAgentRunReplay).toHaveBeenLastCalledWith(AGENT_TEST_REPOSITORY, 1)
    expect(mocks.listAgentRuns).toHaveBeenCalledTimes(2)
    expect(store.runs[agentRun().runId].state).toBe('completed')
  })

  it('groups transitional and blocked states in the seven visible groups', async () => {
    const states = ['queued', 'preparing', 'running', 'pausing', 'paused', 'completed', 'failed', 'cancelling', 'cancelled', 'recoveryBlocked'] as const
    expect(states.length).toBeGreaterThan(0)
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: states.map((state, index) => agentRun({ runId: `${index}`.padStart(32, '0'), state })), nextCursor: null })
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(Object.values(store.groupedRuns).flat()).toHaveLength(states.length)
    expect(store.groupedRuns.running).toHaveLength(3)
    expect(store.groupedRuns.cancelled).toHaveLength(2)
    expect(store.groupedRuns.blocked).toHaveLength(1)
  })

  it('unsubscribes and discards in-flight results on repository change', async () => {
    const unsubscribe = vi.fn()
    mocks.subscribeAgentRuns.mockResolvedValueOnce(unsubscribe)
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('ready')
    await store.open(null)
    expect(unsubscribe).toHaveBeenCalledTimes(1)
    expect(store.phase).toBe('repositoryUnavailable')
    expect(Object.keys(store.runs)).toHaveLength(0)
  })
})
