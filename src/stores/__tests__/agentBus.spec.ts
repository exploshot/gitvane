import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { AgentBusApiError } from '@/api/agentBus'
import { useAgentBusStore } from '@/stores/agentBus'

const mocks = vi.hoisted(() => ({
  listBusInbox: vi.fn(), readBusMessage: vi.fn(), sendBusMessage: vi.fn(),
  getBusMailboxMode: vi.fn(), releaseHeldBusDelivery: vi.fn(), setBusMailboxMode: vi.fn(), subscribeBusChanges: vi.fn(),
}))

vi.mock('@/api/agentBus', () => ({
  ...mocks,
  AgentBusApiError: class extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
}))

const principal = 'human-principal'
const summary = {
  id: 'delivery-1', messageId: 'message-1', threadId: 'thread-1', sender: 'agent-1',
  kind: 'question', state: 'pending', sentAtMs: 1,
}
const delivery = {
  id: summary.id, recipient: principal, state: 'pending', attempts: 0, claimGeneration: 0,
  leasedUntilMs: null, refusalReason: null,
  message: {
    seq: 1, id: summary.messageId, threadId: summary.threadId, sender: summary.sender,
    provenance: 'agent', kind: summary.kind, body: '<img src=x onerror=alert(1)> **bold**', sentAtMs: 1,
  },
}

beforeEach(() => {
  setActivePinia(createPinia())
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listBusInbox.mockResolvedValue({ rows: [summary], nextSeq: 1, hasMore: false })
  mocks.readBusMessage.mockResolvedValue(delivery)
  mocks.sendBusMessage.mockResolvedValue(delivery.message)
  mocks.getBusMailboxMode.mockResolvedValue('accept')
  mocks.releaseHeldBusDelivery.mockResolvedValue(undefined)
  mocks.setBusMailboxMode.mockResolvedValue(undefined)
  mocks.subscribeBusChanges.mockResolvedValue(vi.fn().mockResolvedValue(undefined))
})

describe('agent bus store', () => {
  it('keeps a missing GUI principal in a typed unavailable state', async () => {
    const bus = useAgentBusStore()
    await bus.open(null)
    expect(bus.phase).toBe('unavailable')
    expect(mocks.listBusInbox).not.toHaveBeenCalled()
  })

  it('treats an unavailable bus response as a typed state', async () => {
    const bus = useAgentBusStore()
    mocks.listBusInbox.mockRejectedValueOnce(new AgentBusApiError({
      code: 'agent_bus_storage_unavailable', message: 'bus unavailable',
    }))
    await bus.open(principal)
    expect(bus.phase).toBe('unavailable')
  })

  it('pages the inbox and uses one subscription to refresh without duplicates', async () => {
    const bus = useAgentBusStore()
    let changed: (() => void) | undefined
    mocks.subscribeBusChanges.mockImplementation(async (_principal: string, _seq: number, onChange: () => void) => {
      changed = onChange
      return vi.fn().mockResolvedValue(undefined)
    })
    await bus.open(principal)
    expect(bus.phase).toBe('ready')
    expect(bus.mailboxMode).toBe('accept')
    expect(bus.threads).toHaveLength(1)
    expect(mocks.subscribeBusChanges).toHaveBeenCalledTimes(1)
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [summary], nextSeq: 1, hasMore: false })
    changed?.()
    await vi.waitFor(() => expect(mocks.listBusInbox).toHaveBeenCalledTimes(2))
    expect(bus.rows).toHaveLength(1)
    await bus.selectThread(summary.threadId)
    expect(bus.deliveries[summary.id].message.body).toBe(delivery.message.body)
  })

  it('loads one bounded page at a time', async () => {
    const bus = useAgentBusStore()
    const later = { ...summary, id: 'delivery-2', messageId: 'message-2', sentAtMs: 2 }
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [summary], nextSeq: 1, hasMore: true })
      .mockResolvedValueOnce({ rows: [later], nextSeq: 2, hasMore: false })
    await bus.open(principal)
    expect(bus.rows).toHaveLength(1)
    expect(bus.hasMore).toBe(true)
    await bus.loadMore()
    expect(bus.rows).toHaveLength(2)
    expect(bus.hasMore).toBe(false)
    expect(mocks.listBusInbox).toHaveBeenCalledTimes(2)
  })

  it('toggles the mailbox mode through IPC and keeps the prior mode on failure', async () => {
    const bus = useAgentBusStore()
    await bus.open(principal)
    await bus.setMode('accept')
    expect(mocks.setBusMailboxMode).toHaveBeenCalledWith(principal, 'accept')
    expect(bus.mailboxMode).toBe('accept')
    mocks.setBusMailboxMode.mockRejectedValueOnce(new Error('refused'))
    await bus.setMode('refuse')
    expect(bus.mailboxMode).toBe('accept')
    expect(bus.phase).toBe('error')
  })

  it('releases a held delivery and updates its visible state', async () => {
    const bus = useAgentBusStore()
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [{ ...summary, state: 'held' }], nextSeq: 1, hasMore: false })
    await bus.open(principal)
    await bus.selectThread(summary.threadId)
    await bus.releaseHeld(summary.id)
    expect(mocks.releaseHeldBusDelivery).toHaveBeenCalledWith(summary.id)
    expect(bus.rows[0]?.state).toBe('pending')
    expect(bus.deliveries[summary.id]?.state).toBe('pending')
  })

  it('replies on the same bus thread and stops the subscription', async () => {
    const bus = useAgentBusStore()
    const unsubscribe = vi.fn().mockResolvedValue(undefined)
    mocks.subscribeBusChanges.mockResolvedValueOnce(unsubscribe)
    mocks.sendBusMessage.mockResolvedValueOnce({ ...delivery.message, id: 'sent-message-1', seq: 2, sender: principal, body: 'answer' })
    await bus.open(principal)
    await bus.selectThread(summary.threadId)
    await bus.reply('answer')
    expect(mocks.sendBusMessage).toHaveBeenCalledWith(expect.objectContaining({
      threadId: summary.threadId, recipients: [summary.sender], body: 'answer',
      parentMessageId: summary.messageId,
    }))
    expect(bus.selectedMessages.map(message => message.id)).toEqual([delivery.message.id, 'sent-message-1'])
    bus.stop()
    expect(unsubscribe).toHaveBeenCalledTimes(1)
  })

  it('unsubscribes only the subscription acquired by a stale open', async () => {
    const bus = useAgentBusStore()
    let releaseFirst: ((value: () => Promise<void>) => void) | undefined
    const firstUnsubscribe = vi.fn().mockResolvedValue(undefined)
    const secondUnsubscribe = vi.fn().mockResolvedValue(undefined)
    mocks.subscribeBusChanges.mockImplementationOnce(() => new Promise(resolve => { releaseFirst = resolve }))
      .mockResolvedValueOnce(secondUnsubscribe)
    const first = bus.open(principal)
    await bus.open(principal)
    releaseFirst?.(firstUnsubscribe)
    await first
    expect(firstUnsubscribe).toHaveBeenCalledTimes(1)
    expect(secondUnsubscribe).not.toHaveBeenCalled()
    bus.stop()
    expect(secondUnsubscribe).toHaveBeenCalledTimes(1)
  })

  it('uses a review reply for messages on a review thread', async () => {
    const bus = useAgentBusStore()
    const review = { ...summary, kind: 'reviewRequest' }
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [review], nextSeq: 1, hasMore: false })
    await bus.open(principal)
    await bus.selectThread(review.threadId)
    await bus.reply('review response')
    expect(mocks.sendBusMessage).toHaveBeenCalledWith(expect.objectContaining({ kind: 'reviewReply' }))
  })
})
