import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcAgentBusPanel from '@/components/organisms/GcAgentBusPanel.vue'
import { AGENT_BUS_COPY } from '@/constants/agentBus'

const mocks = vi.hoisted(() => ({
  listBusInbox: vi.fn(), readBusMessage: vi.fn(), sendBusMessage: vi.fn(),
  setBusMailboxMode: vi.fn(), subscribeBusChanges: vi.fn(),
}))

vi.mock('@/api/agentBus', () => ({
  ...mocks,
  AgentBusApiError: class extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
}))

const principal = 'human-principal'
const body = '<img src=x onerror=alert(1)> **bold** [link](javascript:alert(1))'
const summary = {
  id: 'delivery', messageId: 'message', threadId: 'thread', sender: 'agent',
  kind: 'question', state: 'pending', sentAtMs: 1,
}

beforeEach(() => {
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listBusInbox.mockResolvedValue({ rows: [summary], nextSeq: 1, hasMore: false })
  mocks.readBusMessage.mockResolvedValue({
    id: summary.id, recipient: principal, state: 'pending', attempts: 0,
    claimGeneration: 0, leasedUntilMs: null, refusalReason: null,
    message: { seq: 1, id: 'message', threadId: 'thread', sender: 'agent',
      provenance: 'agent', kind: 'question', body, sentAtMs: 1 },
  })
  mocks.setBusMailboxMode.mockResolvedValue(undefined)
  mocks.subscribeBusChanges.mockResolvedValue(vi.fn().mockResolvedValue(undefined))
})

describe('GcAgentBusPanel', () => {
  it('renders HTML and markdown message bodies as literal text', async () => {
    const wrapper = mount(GcAgentBusPanel, { props: { principalId: principal }, global: { plugins: [createPinia()] } })
    await flushPromises()
    await wrapper.get('[data-ui="agent-bus.thread.thread"]').trigger('click')
    await flushPromises()
    const text = wrapper.get('[data-ui="agent-bus.body"]')
    expect(text.text()).toBe(body)
    expect(text.find('img').exists()).toBe(false)
    expect(text.find('a').exists()).toBe(false)
    expect(text.find('strong').exists()).toBe(false)
  })

  it('offers the mailbox mode toggle and submits a change', async () => {
    const wrapper = mount(GcAgentBusPanel, { props: { principalId: principal }, global: { plugins: [createPinia()] } })
    await flushPromises()
    await wrapper.get('[data-ui="agent-bus.mode"]').setValue('refuse')
    await flushPromises()
    expect(mocks.setBusMailboxMode).toHaveBeenCalledWith(principal, 'refuse')
  })

  it('shows an unavailable state when no mailbox was supplied', async () => {
    const wrapper = mount(GcAgentBusPanel, { props: { principalId: null }, global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-bus.unavailable"]').text()).toContain(AGENT_BUS_COPY.unavailable)
  })
})
