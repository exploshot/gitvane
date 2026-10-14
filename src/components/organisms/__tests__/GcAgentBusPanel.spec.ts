import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcAgentBusPanel from '@/components/organisms/GcAgentBusPanel.vue'
import { AGENT_BUS_COPY } from '@/constants/agentBus'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const mocks = vi.hoisted(() => ({
  listBusInbox: vi.fn(), listRecentBusInbox: vi.fn(), sendBusMessage: vi.fn(),
  getBusMailboxMode: vi.fn(), releaseHeldBusDelivery: vi.fn(), setBusMailboxMode: vi.fn(), subscribeBusChanges: vi.fn(),
}))

vi.mock('@/api/agentBus', () => ({
  ...mocks,
  AgentBusApiError: class extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
}))

const principal = 'human-principal'
const body = '<img src=x onerror=alert(1)> **bold** [link](javascript:alert(1))'
const incoming = {
  message: { seq: 1, id: 'message', threadId: 'thread', sender: 'agent',
    provenance: 'agent', kind: 'question', body, sentAtMs: 1 },
  delivery: { id: 'delivery', recipient: principal, state: 'pending', ackedAtMs: null, refusalReason: null },
  receipts: [],
}
const outgoing = {
  message: { seq: 2, id: 'sent-message', threadId: 'thread', sender: principal,
    provenance: 'human', kind: 'answer', body: 'my reply', sentAtMs: 2 },
  delivery: null,
  receipts: [{ id: 'sent-delivery', recipient: 'agent', state: 'acked', ackedAtMs: 3, refusalReason: null }],
}

beforeEach(() => {
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listBusInbox.mockResolvedValue({ rows: [incoming], nextSeq: 1, hasMore: false })
  mocks.listRecentBusInbox.mockResolvedValue({ rows: [incoming], nextSeq: 1, hasMore: false })
  mocks.setBusMailboxMode.mockResolvedValue(undefined)
  mocks.getBusMailboxMode.mockResolvedValue('accept')
  mocks.sendBusMessage.mockResolvedValue(outgoing.message)
  mocks.subscribeBusChanges.mockResolvedValue(vi.fn().mockResolvedValue(undefined))
})

describe('GcAgentBusPanel', () => {
  it('tracks one mailbox load until it settles without inline progress', async () => {
    let finish!: (value: { rows: (typeof incoming)[]; nextSeq: number; hasMore: boolean }) => void
    mocks.listBusInbox.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const pinia = createPinia()
    const tasks = useBackgroundTasksStore(pinia)
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    const wrapper = mount(GcAgentBusPanel, { props: { principalId: principal }, global: { plugins: [pinia] } })
    await flushPromises()
    expect(begin.mock.calls.filter(([start]) => start.subject === AGENT_BUS_COPY.loading)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(AGENT_BUS_COPY.loading)
    const task = tasks.tasks.find(item => item.subject === AGENT_BUS_COPY.loading)
    finish({ rows: [incoming], nextSeq: 1, hasMore: false })
    await flushPromises()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it('publishes one mailbox load failure from the store', async () => {
    mocks.listBusInbox.mockRejectedValueOnce(new Error('mailbox failed'))
    const pinia = createPinia()
    const wrapper = mount(GcAgentBusPanel, { props: { principalId: principal }, global: { plugins: [pinia] } })
    await flushPromises()
    const messages = useMessagesStore(pinia).items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toBe('mailbox failed')
    expect(messages[0]?.count).toBe(1)
    wrapper.unmount()
  })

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

  it('shows a sent reply in the open thread', async () => {
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [incoming], nextSeq: 1, hasMore: false })
      .mockResolvedValueOnce({ rows: [incoming, outgoing], nextSeq: 2, hasMore: false })
    const wrapper = mount(GcAgentBusPanel, { props: { principalId: principal }, global: { plugins: [createPinia()] } })
    await flushPromises()
    await wrapper.get('[data-ui="agent-bus.thread.thread"]').trigger('click')
    await flushPromises()
    await wrapper.get('textarea').setValue('my reply')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(wrapper.findAll('[data-ui="agent-bus.body"]').map(item => item.text())).toEqual([body, 'my reply'])
  })

  it('rehydrates sent replies and delivery receipts in the panel', async () => {
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [incoming, outgoing], nextSeq: 2, hasMore: false })
    const wrapper = mount(GcAgentBusPanel, { props: { principalId: principal }, global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-bus.thread.thread"]').text()).toContain(String([incoming, outgoing].length))
    await wrapper.get('[data-ui="agent-bus.thread.thread"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-ui="agent-bus.body"]').map(item => item.text())).toEqual([body, 'my reply'])
    expect(wrapper.get('[data-ui="agent-bus.receipt"]').text()).toContain(`agent · ${AGENT_BUS_COPY.deliveryState.acked}`)
    expect(mocks.sendBusMessage).not.toHaveBeenCalled()
  })

  it('shows an unavailable state when no mailbox was supplied', async () => {
    const wrapper = mount(GcAgentBusPanel, { props: { principalId: null }, global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-bus.unavailable"]').text()).not.toContain(AGENT_BUS_COPY.unavailable)
  })
})
