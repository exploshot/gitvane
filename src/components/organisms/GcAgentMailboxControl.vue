<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  AgentBusApiError, getAgentBusMailboxes, listAgentBusHeldDeliveries,
  releaseAgentBusHeldDelivery, setAgentBusMailboxMode,
} from '@/api/agentBus'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import {
  AGENT_BUS_COPY, AGENT_BUS_INITIAL_SEQUENCE, AGENT_BUS_MAILBOX_POLL_MS, AGENT_BUS_PAGE_LIMIT, AGENT_BUS_UNAVAILABLE_CODES,
} from '@/constants/agentBus'
import { isRepositoryUnavailableCode } from '@/constants/repositoryRefresh'
import { useAgentBusStore } from '@/stores/agentBus'
import { useMessagesStore } from '@/stores/messages'
import { TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { AgentRunId, BusDeliveryId, BusMailbox, BusPage, MailboxMode } from '@/types/generated/bindings'

const props = defineProps<{ runId: AgentRunId; runRevision: number }>()
const agentBus = useAgentBusStore()
const backgroundTasks = useBackgroundTasksStore()
const mailboxes = ref<BusMailbox[]>([])
const heldPages = ref<Record<string, BusPage>>({})
const pending = ref<string | null>(null)
const refreshing = computed(() => backgroundTasks.tasks.some(task => task.kind === 'agent-mailbox-refresh'
  && task.identityKey === props.runId && task.outcome === null))
const failure = ref<string | null>(null)
watch(failure, message => {
  if (message) agentBus.reportMailboxFailure(props.runId, message)
})
const modes: readonly MailboxMode[] = ['accept', 'hold', 'refuse']
let generation = 0
let writeRunId: AgentRunId | null = null
let refreshAfterWrite = false
let revisionRefresh: { runId: AgentRunId; queued: boolean } | null = null
let disposed = false
let checking = false
let pollingFailure = false
let mailboxPoll: ReturnType<typeof setInterval> | null = null

async function refresh(runId: AgentRunId, snapshot?: BusMailbox[]): Promise<void> {
  const current = ++generation
  const runRevision = props.runRevision
  const isCurrent = () => generation === current && props.runId === runId && props.runRevision === runRevision
  mailboxes.value = []
  heldPages.value = {}
  failure.value = null
  pollingFailure = false
  try {
    const loaded = snapshot ?? await getAgentBusMailboxes(runId)
    if (!isCurrent()) return
    mailboxes.value = loaded
    const pages = await Promise.allSettled(loaded.map(async mailbox => [mailbox.principalId, await listAgentBusHeldDeliveries(runId, {
      recipient: mailbox.principalId, afterSeq: AGENT_BUS_INITIAL_SEQUENCE, limit: AGENT_BUS_PAGE_LIMIT,
    })] as const))
    if (isCurrent()) {
      const unavailable = pages.some(page => page.status === 'rejected'
        && page.reason instanceof AgentBusApiError && isUnavailable(page.reason))
      if (unavailable) {
        mailboxes.value = []
        heldPages.value = {}
        failure.value = AGENT_BUS_COPY.modeChangeUnavailable
        return
      }
      heldPages.value = Object.fromEntries(pages.flatMap(page => page.status === 'fulfilled' ? [page.value] : []))
      if (pages.some(page => page.status === 'rejected')) failure.value = AGENT_BUS_COPY.heldUnavailable
      else useMessagesStore().dismissKey(`agent-mailbox:refresh:${runId}`)
    }
  } catch (reason) {
    if (isCurrent()) failure.value = failureText(reason)
  }
}

async function trackedRefresh(runId: AgentRunId, revision: number, snapshot?: BusMailbox[]): Promise<void> {
  await backgroundTasks.trackMailboxRefresh(runId, revision, async () => {
    await refresh(runId, snapshot)
    return failure.value === null ? TASK_SETTLED : taskFailed(failure.value)
  }, () => !disposed && props.runId === runId)
}

async function refreshRevision(): Promise<void> {
  const runId = props.runId
  if (revisionRefresh?.runId === runId) {
    revisionRefresh.queued = true
    backgroundTasks.updateMailboxRefreshRevision(runId, props.runRevision)
    mailboxes.value = []
    heldPages.value = {}
    return
  }
  const activeRefresh = { runId, queued: false }
  revisionRefresh = activeRefresh
  const revision = props.runRevision
  try {
    await backgroundTasks.trackMailboxRefresh(runId, revision, async () => {
      let outcome = TASK_SETTLED
      do {
        activeRefresh.queued = false
        if (disposed || props.runId !== runId) return TASK_ABANDONED
        backgroundTasks.updateMailboxRefreshRevision(runId, props.runRevision)
        await refresh(runId)
        outcome = failure.value === null ? TASK_SETTLED : taskFailed(failure.value)
      } while (activeRefresh.queued && !disposed && props.runId === runId)
      return outcome
    }, () => !disposed && props.runId === runId)
  } finally {
    const stillActive = revisionRefresh === activeRefresh
    if (stillActive) revisionRefresh = null
    if (stillActive && activeRefresh.queued && !disposed && props.runId === runId) {
      void refreshRevision()
    }
  }
}

async function pollMailboxRevisions(): Promise<void> {
  if (checking || refreshing.value || pending.value !== null) return
  checking = true
  const runId = props.runId
  const current = generation
  try {
    const loaded = await getAgentBusMailboxes(runId)
    if (generation !== current || props.runId !== runId) return
    const changed = loaded.length !== mailboxes.value.length || loaded.some((mailbox, index) => {
      const displayed = mailboxes.value[index]
      return displayed === undefined || displayed.principalId !== mailbox.principalId || displayed.mode !== mailbox.mode
        || displayed.revision !== mailbox.revision
    })
    if (changed) await trackedRefresh(runId, props.runRevision, loaded)
    else if (pollingFailure) {
      failure.value = null
      pollingFailure = false
      useMessagesStore().dismissKey(`agent-mailbox:refresh:${runId}`)
    }
  } catch (reason) {
    if (generation === current && props.runId === runId) {
      failure.value = failureText(reason)
      pollingFailure = true
      if (reason instanceof AgentBusApiError && isUnavailable(reason)) {
        mailboxes.value = []
        heldPages.value = {}
      }
    }
  } finally {
    checking = false
  }
}

onMounted(() => { mailboxPoll = setInterval(() => { void pollMailboxRevisions() }, AGENT_BUS_MAILBOX_POLL_MS) })
onBeforeUnmount(() => {
  disposed = true
  generation += 1
  backgroundTasks.abandonOwner(props.runId, ['agent-mailbox-refresh'])
  if (mailboxPoll !== null) clearInterval(mailboxPoll)
})

watch(() => [props.runId, props.runRevision] as const, ([runId], previous) => {
  const previousRunId = previous?.[0]
  if (previousRunId !== undefined && previousRunId !== runId) {
    backgroundTasks.abandonOwner(previousRunId, ['agent-mailbox-refresh'])
  }
  if (pending.value !== null && writeRunId === runId) {
    refreshAfterWrite = true
    return
  }
  void refreshRevision()
}, { immediate: true })

function failureText(reason: unknown): string {
  if (reason instanceof AgentBusApiError) {
    if (reason.ipcError.code === 'agent_bus_grant_denied') return AGENT_BUS_COPY.modeChangeDenied
    if (isUnavailable(reason)) {
      return AGENT_BUS_COPY.modeChangeUnavailable
    }
  }
  return AGENT_BUS_COPY.modeChangeFailed
}

function isUnavailable(reason: AgentBusApiError): boolean {
  return AGENT_BUS_UNAVAILABLE_CODES.has(reason.ipcError.code)
    || isRepositoryUnavailableCode(reason.ipcError.code) || reason.ipcError.code === 'validation'
}

async function changeMode(mailbox: BusMailbox, event: Event): Promise<void> {
  const select = event.target
  if (!(select instanceof HTMLSelectElement)) return
  const mode = select.value
  if (mode !== 'accept' && mode !== 'hold' && mode !== 'refuse') return
  const runId = props.runId
  const subject = JSON.stringify([mailbox.principalId, mode])
  const current = ++generation
  writeRunId = runId
  pending.value = mailbox.principalId
  failure.value = null
  pollingFailure = false
  try {
    await setAgentBusMailboxMode(runId, mailbox.principalId, mode)
    useMessagesStore().dismissKey(`agent-mailbox:mode:${runId}:${subject}`)
    if (generation === current) {
      pending.value = null
      refreshAfterWrite = false
      await trackedRefresh(runId, props.runRevision)
    }
  } catch (reason) {
    if (generation === current) {
      select.value = mailbox.mode
      if (reason instanceof AgentBusApiError && isUnavailable(reason)) {
        failure.value = failureText(reason)
        mailboxes.value = []
        heldPages.value = {}
      } else agentBus.reportMailboxFailure(runId, failureText(reason), 'mode', subject)
    }
  } finally {
    if (writeRunId === runId) {
      writeRunId = null
      pending.value = null
    }
    const shouldRefresh = refreshAfterWrite && props.runId === runId && mailboxes.value.length > 0
    refreshAfterWrite = false
    if (shouldRefresh) void trackedRefresh(runId, props.runRevision)
  }
}

async function loadMoreHeld(mailbox: BusMailbox): Promise<void> {
  const page = heldPages.value[mailbox.principalId]
  if (!page?.hasMore || pending.value !== null) return
  const runId = props.runId
  const subject = JSON.stringify([mailbox.principalId, page.nextSeq])
  pending.value = mailbox.principalId
  failure.value = null
  pollingFailure = false
  try {
    const next = await listAgentBusHeldDeliveries(runId, {
      recipient: mailbox.principalId, afterSeq: page.nextSeq, limit: AGENT_BUS_PAGE_LIMIT,
    })
    if (props.runId === runId && heldPages.value[mailbox.principalId] === page) {
      heldPages.value[mailbox.principalId] = { ...next, rows: [...page.rows, ...next.rows] }
      useMessagesStore().dismissKey(`agent-mailbox:page:${runId}:${subject}`)
    }
  } catch (reason) {
    if (props.runId === runId) {
      if (reason instanceof AgentBusApiError && isUnavailable(reason)) {
        failure.value = failureText(reason)
        mailboxes.value = []
        heldPages.value = {}
      } else agentBus.reportMailboxFailure(runId, failureText(reason), 'page', subject)
    }
  } finally {
    pending.value = null
  }
}

async function releaseHeld(mailbox: BusMailbox, deliveryId: BusDeliveryId): Promise<void> {
  if (pending.value !== null) return
  const runId = props.runId
  const subject = JSON.stringify([mailbox.principalId, deliveryId])
  pending.value = mailbox.principalId
  failure.value = null
  pollingFailure = false
  try {
    await releaseAgentBusHeldDelivery(runId, mailbox.principalId, deliveryId)
    useMessagesStore().dismissKey(`agent-mailbox:release:${runId}:${subject}`)
    if (props.runId === runId) await trackedRefresh(runId, props.runRevision)
  } catch (reason) {
    if (props.runId === runId) {
      if (reason instanceof AgentBusApiError && isUnavailable(reason)) {
        failure.value = failureText(reason)
        mailboxes.value = []
        heldPages.value = {}
      } else agentBus.reportMailboxFailure(runId, failureText(reason), 'release', subject)
    }
  } finally {
    pending.value = null
  }
}
</script>

<template>
  <GcSurface variant="island" class="p-gc-14" data-ui="agent-mailboxes.panel">
    <GcSectionHeader variant="panel" :title="AGENT_BUS_COPY.runMailboxes" />
    <GcEmptyState v-if="mailboxes.length === 0 && failure === null && !refreshing" role="status" data-ui="agent-mailboxes.unavailable" icon="messageSquare" :line="AGENT_BUS_COPY.noRunMailbox" />
    <div v-for="mailbox in mailboxes" :key="mailbox.principalId" class="text-gc-12 text-tx2">
      <GcFormField class="block" :label="mailbox.kind === 'agentRun' ? AGENT_BUS_COPY.runMailbox : AGENT_BUS_COPY.sessionMailbox">

        <GcSelect :value="mailbox.mode" :disabled="pending !== null || refreshing" :data-ui="`agent-mailboxes.mode.${mailbox.kind}`"
          @change="changeMode(mailbox, $event)">
          <option v-for="mode in modes" :key="mode" :value="mode">{{ AGENT_BUS_COPY[mode] }}</option>
        </GcSelect>
      </GcFormField>
      <div v-if="heldPages[mailbox.principalId]?.rows.length" class="mt-gc-8" :data-ui="`agent-mailboxes.held.${mailbox.kind}`">
        <p>{{ AGENT_BUS_COPY.heldMessages }}</p>
        <ul>
          <li v-for="row in heldPages[mailbox.principalId]?.rows" :key="row.id">
            <span>{{ row.sender }} · {{ row.messageId }}</span>
            <GcButton size="row" :disabled="pending !== null || refreshing" @click="releaseHeld(mailbox, row.id)">
              {{ AGENT_BUS_COPY.releaseHeld }}
            </GcButton>
          </li>
        </ul>
        <GcButton v-if="heldPages[mailbox.principalId]?.hasMore" size="row" :disabled="pending !== null || refreshing"
          @click="loadMoreHeld(mailbox)">{{ AGENT_BUS_COPY.moreHeld }}</GcButton>
      </div>
    </div>
  </GcSurface>
</template>
