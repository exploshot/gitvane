import { computed, ref } from 'vue'
import { defineStore } from 'pinia'
import {
  AgentBusApiError, listBusInbox, listRecentBusInbox, sendBusMessage,
  getBusMailboxMode, releaseHeldBusDelivery, setBusMailboxMode, subscribeBusChanges, bridgeReviewBusComment,
} from '@/api/agentBus'
import { AGENT_BUS_COPY, AGENT_BUS_FOCUS_PAGE_BUDGET, AGENT_BUS_INITIAL_SEQUENCE, AGENT_BUS_PAGE_LIMIT, AGENT_BUS_PROBE_LIMIT, AGENT_BUS_UNAVAILABLE_CODES } from '@/constants/agentBus'
import { useMessagesStore } from '@/stores/messages'
import { PROVIDER_COPY } from '@/constants/providers'
import { isRepositoryUnavailableCode } from '@/constants/repositoryRefresh'
import type {
  BusConversationEntry, BusMessageKind, BusPrincipalId, BusReviewBridge, BusThreadId, MailboxMode, ProviderReviewComment,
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
  const historyRows = ref<BusConversationEntry[]>([])
  const recentRows = ref<BusConversationEntry[]>([])
  const rows = computed(() => {
    const byId = new Map<string, BusConversationEntry>(
      historyRows.value.map((row): [string, BusConversationEntry] => [row.message.id, row]),
    )
    for (const row of recentRows.value) byId.set(row.message.id, row)
    return [...byId.values()].sort((left, right) => left.message.seq - right.message.seq)
  })
  const selectedThreadId = ref<BusThreadId | null>(null)
  const requestedThreadId = ref<BusThreadId | null>(null)
  const reviewBridge = ref<BusReviewBridge | null>(null)
  const nextSeq = ref(AGENT_BUS_INITIAL_SEQUENCE)
  const hasMore = ref(false)
  const mailboxMode = ref<MailboxMode | null>(null)
  const pending = ref(false)
  const threads = computed(() => {
    const grouped = new Map<BusThreadId, BusConversationEntry[]>()
    for (const row of rows.value) {
      const group = grouped.get(row.message.threadId)
      if (group === undefined) grouped.set(row.message.threadId, [row])
      else group.push(row)
    }
    return [...grouped.entries()].map(([id, messages]) => ({ id, messages }))
  })
  const selectedConversation = computed(() => rows.value.filter(row => row.message.threadId === selectedThreadId.value))
  const reportedRefusals = new Map<string, string>()
  function publishDeliveryRefusals(entries: readonly BusConversationEntry[]): void {
    for (const entry of entries) {
      for (const receipt of entry.receipts) {
        const id = String(receipt.id)
        if (receipt.refusalReason === null) {
          reportedRefusals.delete(id)
          useMessagesStore().dismissKey(`agent-bus-delivery:${receipt.id}`)
          continue
        }
        if (reportedRefusals.get(id) === receipt.refusalReason) continue
        reportedRefusals.set(id, receipt.refusalReason)
        useMessagesStore().add({ key: `agent-bus-delivery:${receipt.id}`,
          identity: { kind: 'agent-bus-delivery', subject: id }, severity: 'error',
          source: AGENT_BUS_COPY.title, text: receipt.refusalReason })
      }
    }
  }
  let generation = 0
  let unsubscribe: (() => Promise<void>) | null = null
  let pageRequest: Promise<void> | null = null

  function current(principal: BusPrincipalId, epoch: number): boolean {
    return generation === epoch && principalId.value === principal
  }

  function failedPhase(): boolean {
    return phase.value === 'error' || phase.value === 'unavailable'
  }

  function publishFailure(reason: unknown, principal: BusPrincipalId, epoch: number, key: string,
    retry: () => Promise<void>): void {
    if (!current(principal, epoch)) return
    const message = reason instanceof Error ? reason.message : String(reason)
    error.value = message
    const repositoryUnavailable = reason instanceof AgentBusApiError && isRepositoryUnavailableCode(reason.ipcError.code)
    if (repositoryUnavailable) {
      historyRows.value = []
      recentRows.value = []
    }
    phase.value = reason instanceof AgentBusApiError && (AGENT_BUS_UNAVAILABLE_CODES.has(reason.ipcError.code)
      || repositoryUnavailable)
      ? 'unavailable' : 'error'
    useMessagesStore().add({ key, severity: 'error', source: AGENT_BUS_COPY.title, text: message,
      action: { label: AGENT_BUS_COPY.retry, disabled: () => !current(principal, epoch), run: retry } })
  }

  function stop(): void {
    generation += 1
    reportedRefusals.clear()
    const old = unsubscribe
    const previousPrincipal = principalId.value
    unsubscribe = null
    if (old !== null) void old().then(() => {
      if (previousPrincipal !== null) useMessagesStore().dismissKey(`agent-bus:unsubscribe:${previousPrincipal}`)
    }).catch(reason => {
      useMessagesStore().add({ key: `agent-bus:unsubscribe:${previousPrincipal}`, severity: 'error',
        source: AGENT_BUS_COPY.title, text: reason instanceof Error ? reason.message : String(reason) })
    })
    principalId.value = null
    phase.value = 'idle'
    error.value = null
    historyRows.value = []
    recentRows.value = []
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
      publishDeliveryRefusals(page.rows)
      const known = new Map<string, number>(historyRows.value.map((row, index): [string, number] => [row.message.id, index]))
      for (const row of page.rows) {
        const index = known.get(row.message.id)
        if (index === undefined) historyRows.value.push(row)
        else historyRows.value[index] = row
      }
      nextSeq.value = page.nextSeq
      hasMore.value = page.hasMore
    })()
    pageRequest = request
    try { await request } finally { if (pageRequest === request) pageRequest = null }
  }

  async function refresh(principal: BusPrincipalId, epoch: number): Promise<void> {
    const ongoing = pageRequest
    if (ongoing !== null) await ongoing
    if (!current(principal, epoch)) return
    const request = (async () => {
      const historyCursor = nextSeq.value
      const [first, recent] = await Promise.all([
        listBusInbox({ recipient: principal, afterSeq: AGENT_BUS_INITIAL_SEQUENCE, limit: AGENT_BUS_PAGE_LIMIT }),
        listRecentBusInbox(principal, AGENT_BUS_PAGE_LIMIT),
      ])
      if (!current(principal, epoch)) return
      const loaded = historyCursor > AGENT_BUS_INITIAL_SEQUENCE
      const refreshed = [...first.rows]
      let page = first
      while (loaded && page.hasMore && page.nextSeq < historyCursor) {
        page = await listBusInbox({ recipient: principal, afterSeq: page.nextSeq, limit: AGENT_BUS_PAGE_LIMIT })
        if (!current(principal, epoch)) return
        refreshed.push(...page.rows)
      }
      publishDeliveryRefusals(refreshed)
      publishDeliveryRefusals(recent.rows)
      historyRows.value = refreshed
      recentRows.value = recent.rows
      if (!loaded) {
        nextSeq.value = first.nextSeq
      }
      const oldestRecent = recent.rows[0]
      hasMore.value = loaded ? hasMore.value && page.hasMore : first.hasMore
      if (!hasMore.value && oldestRecent !== undefined && oldestRecent.message.seq > nextSeq.value) {
        const probe = await listBusInbox({ recipient: principal, afterSeq: nextSeq.value, limit: AGENT_BUS_PROBE_LIMIT })
        if (!current(principal, epoch)) return
        const earliestUnread = probe.rows[0]
        hasMore.value = earliestUnread !== undefined && earliestUnread.message.seq < oldestRecent.message.seq
      }
      useMessagesStore().dismissKey(`agent-bus:refresh:${principal}`)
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
      const acquired = await subscribeBusChanges(principal, nextSeq.value, () => {
        void (async () => {
          if (!current(principal, epoch)) return
          await refresh(principal, epoch)
        })().catch(reason => {
          publishFailure(reason, principal, epoch, `agent-bus:refresh:${principal}`, () => open(principal))
        })
      })
      if (!current(principal, epoch)) {
        await acquired()
        return
      }
      unsubscribe = acquired
      await load(principal, epoch)
      for (let page = 1; current(principal, epoch) && requestedThreadId.value !== null
        && !rows.value.some(row => row.message.threadId === requestedThreadId.value)
        && hasMore.value && page < AGENT_BUS_FOCUS_PAGE_BUDGET; page += 1) {
        await load(principal, epoch)
      }
      const mode = await getBusMailboxMode()
      if (!current(principal, epoch)) return
      mailboxMode.value = mode
      if (requestedThreadId.value !== null && rows.value.some(row => row.message.threadId === requestedThreadId.value)) {
        await selectThread(requestedThreadId.value)
        requestedThreadId.value = null
      }
      if (failedPhase()) return
      phase.value = 'ready'
      useMessagesStore().dismissKey(`agent-bus:open:${principal}`)
    } catch (reason) {
      publishFailure(reason, principal, epoch, `agent-bus:open:${principal}`, () => open(principal))
    }
  }

  async function selectThread(id: BusThreadId): Promise<void> {
    selectedThreadId.value = id
  }

  function focusThread(id: BusThreadId): void {
    requestedThreadId.value = id
    if (rows.value.some(row => row.message.threadId === id)) {
      void selectThread(id)
    }
  }

  function focusBridge(bridge: BusReviewBridge): void {
    reviewBridge.value = bridge
    focusThread(bridge.threadId)
  }

  async function bridgeReviewThread(id: string, reviewRef: string, comments: readonly ProviderReviewComment[]): Promise<boolean> {
    const failureKey = JSON.stringify(['review-bridge', id, reviewRef, comments.map(comment => comment.id)])
    try {
      let bridge: BusReviewBridge | null = null
      for (const comment of comments) bridge = await bridgeReviewBusComment(reviewRef, comment.id, comment.body)
      if (bridge !== null) focusBridge(bridge)
      useMessagesStore().dismissKey(failureKey)
      return true
    } catch (reason) {
      useMessagesStore().add({ key: failureKey, severity: 'error', source: PROVIDER_COPY.title,
        text: reason instanceof Error ? reason.message : AGENT_BUS_COPY.reviewBridgeFailed,
        action: { label: AGENT_BUS_COPY.retry, run: async () => { await bridgeReviewThread(id, reviewRef, comments) } } })
      return false
    }
  }

  function reportMailboxFailure(runId: string, message: string,
    operation?: 'mode' | 'page' | 'release', principalId?: string): void {
    const key = operation === undefined ? `agent-mailbox:refresh:${runId}`
      : `agent-mailbox:${operation}:${runId}:${principalId}`
    useMessagesStore().add({ key, severity: 'error', source: AGENT_BUS_COPY.runMailboxes, text: message })
  }

  async function loadMore(): Promise<void> {
    const principal = principalId.value
    if (principal === null || !hasMore.value) return
    const epoch = generation
    try {
      await load(principal, epoch)
      if (current(principal, epoch)) useMessagesStore().dismissKey(`agent-bus:page:${principal}`)
    }
    catch (reason) {
      publishFailure(reason, principal, epoch, `agent-bus:page:${principal}`, loadMore)
    }
  }

  async function setMode(mode: MailboxMode): Promise<void> {
    const principal = principalId.value
    if (principal === null) return
    const epoch = generation
    pending.value = true
    try {
      await setBusMailboxMode(principal, mode)
      if (current(principal, epoch)) {
        mailboxMode.value = mode
        useMessagesStore().dismissKey(`agent-bus:mode:${principal}:${mode}`)
      }
    } catch (reason) {
      publishFailure(reason, principal, epoch, `agent-bus:mode:${principal}:${mode}`, () => setMode(mode))
    }
    finally { if (current(principal, epoch)) pending.value = false }
  }

  async function releaseHeld(deliveryId: string): Promise<void> {
    const principal = principalId.value
    if (principal === null) return
    const epoch = generation
    pending.value = true
    try {
      await releaseHeldBusDelivery(deliveryId)
      if (!current(principal, epoch)) return
      const row = rows.value.find(item => item.delivery?.id === deliveryId)
      if (row?.delivery !== undefined && row.delivery !== null) row.delivery.state = 'pending'
      useMessagesStore().dismissKey(`agent-bus:release:${deliveryId}`)
    } catch (reason) {
      publishFailure(reason, principal, epoch, `agent-bus:release:${deliveryId}`, () => releaseHeld(deliveryId))
    }
    finally { if (current(principal, epoch)) pending.value = false }
  }

  async function reply(body: string): Promise<void> {
    const principal = principalId.value
    const last = selectedConversation.value.filter(row => row.delivery !== null).at(-1)
    if (principal === null || last === undefined || body.trim().length === 0) return
    const epoch = generation
    pending.value = true
    try {
      await sendBusMessage({
        threadId: last.message.threadId, recipients: [last.message.sender], kind: replyKind(last.message.kind), body,
        idempotencyKey: crypto.randomUUID(), parentMessageId: last.message.id,
      })
      if (current(principal, epoch)) await refresh(principal, epoch)
      if (current(principal, epoch)) useMessagesStore().dismissKey(`agent-bus:reply:${last.message.id}`)
    } catch (reason) {
      publishFailure(reason, principal, epoch, `agent-bus:reply:${last.message.id}`, () => reply(body))
    }
    finally { if (current(principal, epoch)) pending.value = false }
  }

  return {
    principalId, phase, error, rows, selectedThreadId, selectedConversation, reviewBridge,
    threads, hasMore, mailboxMode, pending, open, stop, loadMore, selectThread, focusBridge,
    bridgeReviewThread, reportMailboxFailure, setMode, releaseHeld, reply,
  }
})
