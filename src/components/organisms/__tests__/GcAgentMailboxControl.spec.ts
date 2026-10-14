import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcAgentMailboxControl from '@/components/organisms/GcAgentMailboxControl.vue'
import { AGENT_BUS_COPY } from '@/constants/agentBus'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { AGENT_TEST_RUN_ID } from '@/tests/support/agentRunFixtures'

const mocks = vi.hoisted(() => ({
  getAgentBusMailboxes: vi.fn(), listAgentBusHeldDeliveries: vi.fn(),
  releaseAgentBusHeldDelivery: vi.fn(), setAgentBusMailboxMode: vi.fn(),
}))
const OTHER_RUN_ID = '00000000000000000000000000000002'

vi.mock('@/api/agentBus', () => ({
  ...mocks,
  AgentBusApiError: class extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
}))

enableAutoUnmount(afterEach)

beforeEach(() => {
  setActivePinia(createPinia())
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listAgentBusHeldDeliveries.mockResolvedValue({ rows: [], nextSeq: 0, hasMore: false })
})

describe('GcAgentMailboxControl', () => {
  it('keeps mailbox failures in Messages after the background task settles', async () => {
    mocks.getAgentBusMailboxes.mockRejectedValue(new Error('Mailbox request failed'))
    mount(GcAgentMailboxControl, { props: { runId: AGENT_TEST_RUN_ID, runRevision: 1 } })
    await flushPromises()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toMatchObject([{
      kind: 'agent-mailbox-refresh', identityKey: AGENT_TEST_RUN_ID, message: AGENT_BUS_COPY.modeChangeFailed,
    }])
    expect(useMessagesStore().items).toMatchObject([{
      key: `agent-mailbox:${AGENT_TEST_RUN_ID}:${AGENT_BUS_COPY.modeChangeFailed}`,
      text: AGENT_BUS_COPY.modeChangeFailed,
    }])
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('starts the new run task before the previous run request finishes', async () => {
    let resolvePrevious!: (value: unknown) => void
    let resolveCurrent!: (value: unknown) => void
    mocks.getAgentBusMailboxes.mockImplementationOnce(() => new Promise(resolve => { resolvePrevious = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { resolveCurrent = resolve }))
    const wrapper = mount(GcAgentMailboxControl, {
      props: { runId: AGENT_TEST_RUN_ID, runRevision: 1 },
    })
    const backgroundTasks = useBackgroundTasksStore()
    expect(backgroundTasks.tasks).toHaveLength(1)
    await wrapper.setProps({ runId: OTHER_RUN_ID, runRevision: 2 })
    expect(mocks.getAgentBusMailboxes).toHaveBeenCalledTimes(2)
    expect(backgroundTasks.tasks).toHaveLength(1)
    expect(backgroundTasks.tasks[0]).toMatchObject({ kind: 'agent-mailbox-refresh',
      identityKey: OTHER_RUN_ID, subject: '2' })
    expect(wrapper.find('[data-ui="agent-mailboxes.unavailable"]').exists()).toBe(false)
    resolvePrevious([])
    await flushPromises()
    expect(backgroundTasks.tasks).toHaveLength(1)
    resolveCurrent([])
    await flushPromises()
    expect(backgroundTasks.tasks).toHaveLength(0)
  })

  it('coalesces a run revision burst into one trailing mailbox load', async () => {
    let resolveInitial!: (value: unknown) => void
    let resolveTrailing!: (value: unknown) => void
    const mailbox = (revision: number, mode: 'accept' | 'hold') => ({
      principalId: AGENT_TEST_RUN_ID, kind: 'agentRun', revision, mode,
    })
    mocks.getAgentBusMailboxes.mockImplementationOnce(() => new Promise(resolve => { resolveInitial = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { resolveTrailing = resolve }))
    const wrapper = mount(GcAgentMailboxControl, {
      props: { runId: AGENT_TEST_RUN_ID, runRevision: 0 },
    })
    const backgroundTasks = useBackgroundTasksStore()
    expect(backgroundTasks.tasks).toHaveLength(1)
    expect(backgroundTasks.tasks[0]).toMatchObject({ kind: 'agent-mailbox-refresh', subject: '0', identityKey: AGENT_TEST_RUN_ID })
    for (const runRevision of [1, 2, 3, 4]) await wrapper.setProps({ runRevision })
    expect(mocks.getAgentBusMailboxes).toHaveBeenCalledTimes(1)
    expect(backgroundTasks.tasks).toHaveLength(1)
    expect(wrapper.find('p[role="status"]').exists()).toBe(false)
    resolveInitial([mailbox(0, 'accept')])
    await flushPromises()
    expect(mocks.getAgentBusMailboxes).toHaveBeenCalledTimes(2)
    expect(backgroundTasks.tasks[0]).toMatchObject({ subject: '4', identityKey: AGENT_TEST_RUN_ID })
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
    resolveTrailing([mailbox(4, 'hold')])
    await flushPromises()
    expect(mocks.getAgentBusMailboxes).toHaveBeenCalledTimes(2)
    expect(mocks.listAgentBusHeldDeliveries).toHaveBeenCalledTimes(1)
    expect(backgroundTasks.tasks).toHaveLength(0)
    const select = wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element as HTMLSelectElement
    expect(select.value).toBe('hold')
  })
})
