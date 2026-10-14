import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { AgentBusApiError } from '@/api/agentBus'
import { AGENT_BUS_PAGE_LIMIT } from '@/constants/agentBus'
import { useAgentBusStore } from '@/stores/agentBus'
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
const incoming = {
  message: {
    seq: 1, id: 'message-1', threadId: 'thread-1', sender: 'agent-1',
    provenance: 'agent', kind: 'question', body: '<img src=x onerror=alert(1)> **bold**', sentAtMs: 1,
  },
  delivery: { id: 'delivery-1', recipient: principal, state: 'pending', ackedAtMs: null, refusalReason: null },
  receipts: [],
}
const outgoing = {
  message: { seq: 2, id: 'sent-message-1', threadId: incoming.message.threadId, sender: principal,
    provenance: 'human', kind: 'answer', body: 'answer', sentAtMs: 2 },
  delivery: null,
  receipts: [{ id: 'sent-delivery', recipient: incoming.message.sender, state: 'pending', ackedAtMs: null, refusalReason: null }],
}

function incomingAt(seq: number) {
  return {
    ...incoming,
    message: { ...incoming.message, seq, id: `message-${seq}`, sentAtMs: seq },
    delivery: { ...incoming.delivery, id: `delivery-${seq}` },
  }
}

function mockPagedHistory<T extends { message: { seq: number } }>(history: T[]) {
  mocks.listBusInbox.mockImplementation(async ({ afterSeq, limit }: { afterSeq: number; limit: number }) => {
    const following = history.filter(row => row.message.seq > afterSeq)
    const page = following.slice(0, limit)
    return { rows: page, nextSeq: page.at(-1)?.message.seq ?? afterSeq, hasMore: following.length > limit }
  })
  mocks.listRecentBusInbox.mockImplementation(async (_recipient: string, limit: number) => {
    const rows = history.slice(-limit)
    return { rows, nextSeq: rows.at(-1)?.message.seq ?? 0, hasMore: history.length > limit }
  })
}

beforeEach(() => {
  setActivePinia(createPinia())
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listBusInbox.mockResolvedValue({ rows: [incoming], nextSeq: 1, hasMore: false })
  mocks.listRecentBusInbox.mockResolvedValue({ rows: [incoming], nextSeq: 1, hasMore: false })
  mocks.sendBusMessage.mockResolvedValue(outgoing.message)
  mocks.getBusMailboxMode.mockResolvedValue('accept')
  mocks.releaseHeldBusDelivery.mockResolvedValue(undefined)
  mocks.setBusMailboxMode.mockResolvedValue(undefined)
  mocks.subscribeBusChanges.mockResolvedValue(vi.fn().mockResolvedValue(undefined))
})

describe('agent bus store', () => {
  it('publishes a refused delivery once with its backend reason', async () => {
    const refused = { ...outgoing, receipts: [{ ...outgoing.receipts[0]!, state: 'refused', refusalReason: 'recipient declined' }] }
    mocks.listBusInbox.mockResolvedValue({ rows: [refused], nextSeq: 2, hasMore: false })
    mocks.listRecentBusInbox.mockResolvedValue({ rows: [refused], nextSeq: 2, hasMore: false })
    const bus = useAgentBusStore()
    await bus.open(principal)
    await vi.waitFor(() => expect(useMessagesStore().items).toMatchObject([{
      identity: { kind: 'agent-bus-delivery', subject: 'sent-delivery' }, text: 'recipient declined',
    }]))
    expect(useMessagesStore().items).toHaveLength(1)
  })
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
    expect(useMessagesStore().items).toMatchObject([{ text: 'bus unavailable', count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it.each(['repository_not_found', 'repository_endpoint_unsupported'] as const)('clears cached messages when %s makes the repository unavailable', async code => {
    const bus = useAgentBusStore()
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [incoming], nextSeq: 1, hasMore: true })
    await bus.open(principal)
    expect(bus.rows).toHaveLength(1)
    mocks.listBusInbox.mockRejectedValueOnce(new AgentBusApiError({ code, message: 'Repository unavailable' }))
    await bus.loadMore()
    expect(bus.phase).toBe('unavailable')
    expect(bus.rows).toEqual([])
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
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [incoming], nextSeq: 1, hasMore: false })
    changed?.()
    await vi.waitFor(() => expect(mocks.listBusInbox).toHaveBeenCalledTimes(2))
    expect(bus.rows).toHaveLength(1)
    await bus.selectThread(incoming.message.threadId)
    expect(bus.selectedConversation[0]?.message.body).toBe(incoming.message.body)
  })

  it('refreshes a persisted delivery receipt when the subscription changes', async () => {
    const bus = useAgentBusStore()
    let changed: (() => void) | undefined
    mocks.subscribeBusChanges.mockImplementation(async (_principal: string, _seq: number, onChange: () => void) => {
      changed = onChange
      return vi.fn().mockResolvedValue(undefined)
    })
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [incoming, outgoing], nextSeq: 2, hasMore: false })
      .mockResolvedValueOnce({ rows: [incoming, {
        ...outgoing,
        receipts: [{ ...outgoing.receipts[0], state: 'acked', ackedAtMs: 3 }],
      }], nextSeq: 2, hasMore: false })
    await bus.open(principal)
    await bus.selectThread(incoming.message.threadId)
    expect(bus.selectedConversation[1]?.receipts[0]?.state).toBe('pending')
    changed?.()
    await vi.waitFor(() => expect(bus.selectedConversation[1]?.receipts[0]?.state).toBe('acked'))
  })

  it('fetches a recent page and preserves the history cursor after a change signal', async () => {
    const bus = useAgentBusStore()
    const history = Array.from({ length: AGENT_BUS_PAGE_LIMIT }, (_, index) => incomingAt(index + 1))
    mockPagedHistory(history)
    let changed: (() => void) | undefined
    mocks.subscribeBusChanges.mockImplementation(async (_principal: string, _seq: number, onChange: () => void) => {
      changed = onChange
      return vi.fn().mockResolvedValue(undefined)
    })
    await bus.open(principal)
    history.push(...Array.from({ length: AGENT_BUS_PAGE_LIMIT * 2 + 1 }, (_, index) => incomingAt(AGENT_BUS_PAGE_LIMIT + index + 1)))
    changed?.()
    await vi.waitFor(() => expect(bus.rows.at(-1)?.message.seq).toBe(history.length))
    expect(bus.rows).toHaveLength(AGENT_BUS_PAGE_LIMIT * 2)
    expect(bus.hasMore).toBe(true)
    expect(mocks.listBusInbox.mock.calls.map(([request]) => request.afterSeq)).toEqual([
      0, 0, AGENT_BUS_PAGE_LIMIT,
    ])
    await bus.loadMore()
    expect(mocks.listBusInbox.mock.lastCall?.[0].afterSeq).toBe(AGENT_BUS_PAGE_LIMIT)
    expect(bus.rows.some(row => row.message.seq === AGENT_BUS_PAGE_LIMIT + 1)).toBe(true)
  })

  it('refreshes a ten-thousand-message mailbox with bounded IPC pages', async () => {
    const bus = useAgentBusStore()
    const history = Array.from({ length: 10_000 }, (_, index) => incomingAt(index + 1))
    mockPagedHistory(history)
    let changed: (() => void) | undefined
    mocks.subscribeBusChanges.mockImplementation(async (_principal: string, _seq: number, onChange: () => void) => {
      changed = onChange
      return vi.fn().mockResolvedValue(undefined)
    })
    await bus.open(principal)
    changed?.()
    await vi.waitFor(() => expect(mocks.listRecentBusInbox).toHaveBeenCalledTimes(1))
    await vi.waitFor(() => expect(bus.rows.at(-1)?.message.seq).toBe(history.length))
    expect(bus.rows).toHaveLength(AGENT_BUS_PAGE_LIMIT * 2)
    expect(mocks.listBusInbox).toHaveBeenCalledTimes(2)
    expect(mocks.listRecentBusInbox).toHaveBeenCalledWith(principal, AGENT_BUS_PAGE_LIMIT)
    history.push(incomingAt(history.length + 1))
    changed?.()
    await vi.waitFor(() => expect(bus.rows.at(-1)?.message.seq).toBe(history.length))
    expect(bus.rows).toHaveLength(AGENT_BUS_PAGE_LIMIT * 2)
    expect(mocks.listBusInbox).toHaveBeenCalledTimes(3)
    expect(mocks.listRecentBusInbox).toHaveBeenCalledTimes(2)
    await bus.loadMore()
    expect(mocks.listBusInbox.mock.lastCall?.[0].afterSeq).toBe(AGENT_BUS_PAGE_LIMIT)
  })

  it('revalidates middle pages on a change signal and removes expired messages', async () => {
    const bus = useAgentBusStore()
    const history = Array.from({ length: AGENT_BUS_PAGE_LIMIT * 3 }, (_, index) => incomingAt(index + 1))
    mockPagedHistory(history)
    let changed: (() => void) | undefined
    mocks.subscribeBusChanges.mockImplementation(async (_principal: string, _seq: number, onChange: () => void) => {
      changed = onChange
      return vi.fn().mockResolvedValue(undefined)
    })
    await bus.open(principal)
    await bus.loadMore()
    await bus.loadMore()
    expect(bus.rows).toHaveLength(AGENT_BUS_PAGE_LIMIT * 3)

    const acknowledgedSeq = AGENT_BUS_PAGE_LIMIT + 25
    const expiredSeq = AGENT_BUS_PAGE_LIMIT * 2
    const acknowledged = incomingAt(acknowledgedSeq)
    history.splice(acknowledgedSeq - 1, 1, {
      ...acknowledged,
      delivery: { ...acknowledged.delivery, state: 'acked' },
    })
    history.splice(expiredSeq - 1, 1)
    history.push(incomingAt(AGENT_BUS_PAGE_LIMIT * 3 + 1))
    changed?.()

    await vi.waitFor(() => {
      expect(bus.rows.find(row => row.message.seq === acknowledgedSeq)?.delivery?.state).toBe('acked')
      expect(bus.rows.some(row => row.message.seq === expiredSeq)).toBe(false)
    })
    expect(bus.rows).toHaveLength(AGENT_BUS_PAGE_LIMIT * 3)
    expect(mocks.listBusInbox.mock.calls.map(([request]) => request.afterSeq)).toEqual([
      0, AGENT_BUS_PAGE_LIMIT, AGENT_BUS_PAGE_LIMIT * 2,
      0, AGENT_BUS_PAGE_LIMIT, AGENT_BUS_PAGE_LIMIT * 2 + 1,
    ])
  })

  it('removes expired messages when the refreshed mailbox is empty', async () => {
    const bus = useAgentBusStore()
    let changed: (() => void) | undefined
    mocks.subscribeBusChanges.mockImplementation(async (_principal: string, _seq: number, onChange: () => void) => {
      changed = onChange
      return vi.fn().mockResolvedValue(undefined)
    })
    await bus.open(principal)
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [], nextSeq: 0, hasMore: false })
    mocks.listRecentBusInbox.mockResolvedValueOnce({ rows: [], nextSeq: 0, hasMore: false })
    changed?.()
    await vi.waitFor(() => expect(mocks.listRecentBusInbox).toHaveBeenCalledTimes(1))
    await vi.waitFor(() => expect(bus.rows).toHaveLength(0))
    expect(bus.hasMore).toBe(false)
  })

  it('shows a sent reply beyond multiple unread pages', async () => {
    const bus = useAgentBusStore()
    const history: Array<ReturnType<typeof incomingAt> | typeof outgoing> =
      Array.from({ length: AGENT_BUS_PAGE_LIMIT }, (_, index) => incomingAt(index + 1))
    mockPagedHistory(history)
    await bus.open(principal)
    await bus.selectThread(incoming.message.threadId)
    mocks.sendBusMessage.mockImplementation(async () => {
      history.push(...Array.from({ length: AGENT_BUS_PAGE_LIMIT * 2 + 1 }, (_, index) => incomingAt(AGENT_BUS_PAGE_LIMIT + index + 1)))
      const reply = { ...outgoing, message: { ...outgoing.message, seq: history.length + 1, sentAtMs: history.length + 1 } }
      history.push(reply)
      return reply.message
    })
    await bus.reply('answer')
    expect(bus.selectedConversation.at(-1)?.message.id).toBe(outgoing.message.id)
    expect(bus.selectedConversation).toHaveLength(AGENT_BUS_PAGE_LIMIT * 2)
    expect(bus.hasMore).toBe(true)
  })

  it('loads one bounded page at a time', async () => {
    const bus = useAgentBusStore()
    const later = { ...incoming,
      message: { ...incoming.message, id: 'message-2', seq: 2, sentAtMs: 2 },
      delivery: { ...incoming.delivery, id: 'delivery-2' },
    }
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [incoming], nextSeq: 1, hasMore: true })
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
    expect(useMessagesStore().items).toMatchObject([{ text: 'refused', count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('releases a held delivery and updates its visible state', async () => {
    const bus = useAgentBusStore()
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [{ ...incoming, delivery: { ...incoming.delivery, state: 'held' } }], nextSeq: 1, hasMore: false })
    await bus.open(principal)
    await bus.selectThread(incoming.message.threadId)
    await bus.releaseHeld(incoming.delivery.id)
    expect(mocks.releaseHeldBusDelivery).toHaveBeenCalledWith(incoming.delivery.id)
    expect(bus.rows[0]?.delivery?.state).toBe('pending')
  })

  it('replies on the same bus thread and stops the subscription', async () => {
    const bus = useAgentBusStore()
    const unsubscribe = vi.fn().mockResolvedValue(undefined)
    mocks.subscribeBusChanges.mockResolvedValueOnce(unsubscribe)
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [incoming], nextSeq: 1, hasMore: false })
      .mockResolvedValueOnce({ rows: [incoming, outgoing], nextSeq: 2, hasMore: false })
    await bus.open(principal)
    await bus.selectThread(incoming.message.threadId)
    await bus.reply('answer')
    expect(mocks.sendBusMessage).toHaveBeenCalledWith(expect.objectContaining({
      threadId: incoming.message.threadId, recipients: [incoming.message.sender], body: 'answer',
      parentMessageId: incoming.message.id,
    }))
    expect(bus.selectedConversation.map(row => row.message.id)).toEqual([incoming.message.id, outgoing.message.id])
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
    const review = { ...incoming, message: { ...incoming.message, kind: 'reviewRequest' } }
    mocks.listBusInbox.mockResolvedValueOnce({ rows: [review], nextSeq: 1, hasMore: false })
    await bus.open(principal)
    await bus.selectThread(review.message.threadId)
    await bus.reply('review response')
    expect(mocks.sendBusMessage).toHaveBeenCalledWith(expect.objectContaining({ kind: 'reviewReply' }))
  })
})
