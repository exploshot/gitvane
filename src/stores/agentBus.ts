import { computed, ref } from 'vue'
import { defineStore } from 'pinia'
import {
  AgentBusApiError, listBusInbox, readBusMessage, sendBusMessage,
  setBusMailboxMode, subscribeBusChanges,
} from '@/api/agentBus'
import { AGENT_BUS_INITIAL_SEQUENCE, AGENT_BUS_PAGE_LIMIT, AGENT_BUS_UNAVAILABLE_CODES } from '@/constants/agentBus'
import type {
  BusDelivery, BusDeliverySummary, BusMessageKind, BusPrincipalId, BusThreadId, MailboxMode,
} from '@/types/generated/bindings'

export type AgentBusPhase = 'idle' | 'loading' | 'ready' | 'unavailable' | 'error'

function replyKind(kind: BusMessageKind): BusMessageKind {
  switch (kind) {
    case 'question':
    case 'answer': return 'answer'
    case 'reviewRequest':
    case 'reviewReply': return 'reviewReply'
    case 'handoff':
    case 'note': return 'note'
  }
}

export const useAgentBusStore = defineStore('agentBus', () => {
  const principalId = ref<BusPrincipalId | null>(null)
  const phase = ref<AgentBusPhase>('idle')
  const error = ref<string | null>(null)
  const rows = ref<BusDeliverySummary[]>([])
  const deliveries = ref<Record<string, BusDelivery>>({})
  const selectedThreadId = ref<BusThreadId | null>(null)
  const nextSeq = ref(AGENT_BUS_INITIAL_SEQUENCE)
  const hasMore = ref(false)
  const mailboxMode = ref<MailboxMode | null>(null)
  const pending = ref(false)
  const threads = computed(() => {
    const grouped = new Map<BusThreadId, BusDeliverySummary[]>()
    for (const row of rows.value) {
      const group = grouped.get(row.threadId)
      if (group === undefined) grouped.set(row.threadId, [row])
      else group.push(row)
    }
    return [...grouped.entries()].map(([id, messages]) => ({ id, messages }))
  })
  const selectedRows = computed(() => rows.value.filter(row => row.threadId === selectedThreadId.value))
  let generation = 0
  let unsubscribe: (() => Promise<void>) | null = null
  let pageRequest: Promise<void> | null = null

  function current(principal: BusPrincipalId, epoch: number): boolean {
    return generation === epoch && principalId.value === principal
  }

  function fail(reason: unknown, principal: BusPrincipalId, epoch: number): void {
    if (!current(principal, epoch)) return
    phase.value = reason instanceof AgentBusApiError && AGENT_BUS_UNAVAILABLE_CODES.has(reason.ipcError.code)
      ? 'unavailable' : 'error'
    error.value = reason instanceof Error ? reason.message : String(reason)
  }

  function stop(): void {
    generation += 1
    const old = unsubscribe
    unsubscribe = null
    if (old !== null) void old().catch(reason => { console.error(reason) })
    principalId.value = null
    phase.value = 'idle'
    error.value = null
    rows.value = []
    deliveries.value = {}
    selectedThreadId.value = null
    nextSeq.value = AGENT_BUS_INITIAL_SEQUENCE
    hasMore.value = false
    mailboxMode.value = null
    pending.value = false
    pageRequest = null
  }

  async function load(principal: BusPrincipalId, epoch: number): Promise<void> {
    if (pageRequest !== null) return pageRequest
    const request = (async () => {
      const page = await listBusInbox({ recipient: principal, afterSeq: nextSeq.value, limit: AGENT_BUS_PAGE_LIMIT })
      if (!current(principal, epoch)) return
      const known = new Set(rows.value.map(row => row.id))
      rows.value.push(...page.rows.filter(row => !known.has(row.id)))
      nextSeq.value = page.nextSeq
      hasMore.value = page.hasMore
    })()
    pageRequest = request
    try { await request } finally { if (pageRequest === request) pageRequest = null }
  }

  async function open(principal: BusPrincipalId | null): Promise<void> {
    stop()
    if (principal === null) {
      phase.value = 'unavailable'
      return
    }
    principalId.value = principal
    phase.value = 'loading'
    const epoch = generation
    try {
      unsubscribe = await subscribeBusChanges(principal, nextSeq.value, () => {
        void (async () => {
          const ongoing = pageRequest
          if (ongoing !== null) await ongoing
          await load(principal, epoch)
          if (selectedThreadId.value !== null) await selectThread(selectedThreadId.value)
        })().catch(reason => fail(reason, principal, epoch))
      })
      await load(principal, epoch)
      if (!current(principal, epoch)) {
        const old = unsubscribe
        unsubscribe = null
        await old()
        return
      }
      phase.value = 'ready'
    } catch (reason) { fail(reason, principal, epoch) }
  }

  async function selectThread(id: BusThreadId): Promise<void> {
    selectedThreadId.value = id
    const principal = principalId.value
    const epoch = generation
    if (principal === null) return
    for (const row of rows.value.filter(item => item.threadId === id)) {
      if (deliveries.value[row.id] !== undefined) continue
      try {
        const delivery = await readBusMessage(row.id)
        if (!current(principal, epoch)) return
        deliveries.value[delivery.id] = delivery
      } catch (reason) { fail(reason, principal, epoch); return }
    }
  }

  async function loadMore(): Promise<void> {
    const principal = principalId.value
    if (principal === null || !hasMore.value) return
    const epoch = generation
    try { await load(principal, epoch) }
    catch (reason) { fail(reason, principal, epoch) }
  }

  async function setMode(mode: MailboxMode): Promise<void> {
    const principal = principalId.value
    if (principal === null) return
    const epoch = generation
    pending.value = true
    try {
      await setBusMailboxMode(principal, mode)
      if (current(principal, epoch)) mailboxMode.value = mode
    } catch (reason) { fail(reason, principal, epoch) }
    finally { if (current(principal, epoch)) pending.value = false }
  }

  async function reply(body: string): Promise<void> {
    const principal = principalId.value
    const last = selectedRows.value.at(-1)
    if (principal === null || last === undefined || body.trim().length === 0) return
    const epoch = generation
    pending.value = true
    try {
      await sendBusMessage({
        threadId: last.threadId, recipients: [last.sender], kind: replyKind(last.kind), body,
        idempotencyKey: crypto.randomUUID(), parentMessageId: last.messageId,
      })
    } catch (reason) { fail(reason, principal, epoch) }
    finally { if (current(principal, epoch)) pending.value = false }
  }

  return {
    principalId, phase, error, rows, deliveries, selectedThreadId, selectedRows,
    threads, hasMore, mailboxMode, pending, open, stop, loadMore, selectThread, setMode, reply,
  }
})
