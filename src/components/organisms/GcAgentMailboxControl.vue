<script setup lang="ts">
import { ref, watch } from 'vue'
import { AgentBusApiError, getAgentBusMailboxes, setAgentBusMailboxMode } from '@/api/agentBus'
import GcCard from '@/components/atoms/GcCard.vue'
import { AGENT_BUS_COPY, AGENT_BUS_UNAVAILABLE_CODES } from '@/constants/agentBus'
import type { AgentRunId, BusMailbox, MailboxMode } from '@/types/generated/bindings'

const props = defineProps<{ runId: AgentRunId; runRevision: number }>()
const mailboxes = ref<BusMailbox[]>([])
const pending = ref<string | null>(null)
const loading = ref(true)
const failure = ref<string | null>(null)
const modes: readonly MailboxMode[] = ['accept', 'hold', 'refuse']
let generation = 0
let writeRunId: AgentRunId | null = null
let refreshAfterWrite = false

async function refresh(runId: AgentRunId): Promise<void> {
  const current = ++generation
  mailboxes.value = []
  loading.value = true
  failure.value = null
  try {
    const loaded = await getAgentBusMailboxes(runId)
    if (generation === current) mailboxes.value = loaded
  } catch (reason) {
    if (generation === current) failure.value = failureText(reason)
  } finally {
    if (generation === current) loading.value = false
  }
}

watch(() => [props.runId, props.runRevision] as const, ([runId]) => {
  if (pending.value !== null && writeRunId === runId) {
    refreshAfterWrite = true
    return
  }
  void refresh(runId)
}, { immediate: true })

function failureText(reason: unknown): string {
  if (reason instanceof AgentBusApiError) {
    if (reason.ipcError.code === 'agent_bus_grant_denied') return AGENT_BUS_COPY.modeChangeDenied
    if (AGENT_BUS_UNAVAILABLE_CODES.has(reason.ipcError.code)) {
      return AGENT_BUS_COPY.modeChangeUnavailable
    }
  }
  return AGENT_BUS_COPY.modeChangeFailed
}

async function changeMode(mailbox: BusMailbox, event: Event): Promise<void> {
  const select = event.target
  if (!(select instanceof HTMLSelectElement)) return
  const mode = select.value
  if (mode !== 'accept' && mode !== 'hold' && mode !== 'refuse') return
  const runId = props.runId
  const current = ++generation
  writeRunId = runId
  pending.value = mailbox.principalId
  failure.value = null
  try {
    await setAgentBusMailboxMode(runId, mailbox.principalId, mode)
    if (generation === current) {
      pending.value = null
      refreshAfterWrite = false
      await refresh(runId)
    }
  } catch (reason) {
    if (generation === current) {
      select.value = mailbox.mode
      failure.value = failureText(reason)
      if (reason instanceof AgentBusApiError && AGENT_BUS_UNAVAILABLE_CODES.has(reason.ipcError.code)) {
        mailboxes.value = []
      }
    }
  } finally {
    if (writeRunId === runId) {
      writeRunId = null
      pending.value = null
    }
    const shouldRefresh = refreshAfterWrite && props.runId === runId && mailboxes.value.length > 0
    refreshAfterWrite = false
    if (shouldRefresh) void refresh(runId)
  }
}
</script>

<template>
  <GcCard class="p-gc-14" data-ui="agent-mailboxes.panel">
    <h2 class="text-gc-13 font-semibold text-tx2">{{ AGENT_BUS_COPY.runMailboxes }}</h2>
    <p v-if="loading" role="status">{{ AGENT_BUS_COPY.loading }}</p>
    <p v-if="failure" role="alert" data-ui="agent-mailboxes.refusal">{{ failure }}</p>
    <p v-if="mailboxes.length === 0 && failure === null && !loading" role="status" data-ui="agent-mailboxes.unavailable">{{ AGENT_BUS_COPY.noRunMailbox }}</p>
    <label v-for="mailbox in mailboxes" :key="mailbox.principalId" class="block text-gc-12 text-tx2">
      {{ mailbox.kind === 'agentRun' ? AGENT_BUS_COPY.runMailbox : AGENT_BUS_COPY.sessionMailbox }}
      <select :value="mailbox.mode" :disabled="pending !== null || loading" :data-ui="`agent-mailboxes.mode.${mailbox.kind}`"
        @change="changeMode(mailbox, $event)">
        <option v-for="mode in modes" :key="mode" :value="mode">{{ AGENT_BUS_COPY[mode] }}</option>
      </select>
    </label>
  </GcCard>
</template>
