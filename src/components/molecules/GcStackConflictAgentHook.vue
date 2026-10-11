<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, onUnmounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { STACK_CONFLICT_AGENT_COPY as copy, STACK_CONFLICT_AGENT_POLL_MS } from '@/constants/stackConflictAgent'
import { commands } from '@/api/ipcCommands'
import type { AgentRun, ConflictAgentProposal, ConflictResolution } from '@/types/generated/bindings'

const props = defineProps<{
  repoPath: string
  operationId: string
  branchName: string
}>()
const emit = defineEmits<{ applied: [] }>()

const available = ref(false)
const resourceUnavailable = ref(false)
const busy = ref(false)
const runId = ref<string | null>(null)
const draft = ref<ConflictAgentProposal | null>(null)
const error = ref<string | null>(null)
const notice = ref<string | null>(null)
const applied = ref(false)
const account = ref<{ id: string; model: string } | null>(null)
const showHook = computed(() => !resourceUnavailable.value && (available.value || runId.value !== null || applied.value))
let generation = 0
let pollTimer: ReturnType<typeof setTimeout> | null = null

function cancelPoll(): void {
  if (pollTimer !== null) clearTimeout(pollTimer)
  pollTimer = null
}

async function refreshAvailability(current: number): Promise<void> {
  try {
    const saved = await commands.getConflictAgentDraft(
      props.repoPath, props.operationId, props.branchName,
    )
    if (current !== generation || saved.status === 'error') return
    if (saved.data !== null) {
      runId.value = saved.data.runId
      draft.value = saved.data.proposal
      if (saved.data.proposal === null) {
        busy.value = true
        void poll(current)
      }
    }
  } catch {
    return
  }
  try {
    const runtime = await commands.conflictAgentAvailable(props.repoPath)
    if (current !== generation || runtime.status === 'error' || runtime.data === null) return
    account.value = { id: runtime.data.accountId, model: runtime.data.modelId }
    available.value = true
  } catch {
    if (current === generation) available.value = false
  }
}

watch(() => [props.repoPath, props.operationId, props.branchName] as const, () => {
  generation += 1
  cancelPoll()
  available.value = false
  resourceUnavailable.value = false
  busy.value = false
  runId.value = null
  draft.value = null
  error.value = null
  notice.value = null
  applied.value = false
  account.value = null
  void refreshAvailability(generation)
}, { immediate: true })

onUnmounted(() => {
  generation += 1
  cancelPoll()
})

function schedulePoll(current: number): void {
  pollTimer = setTimeout(() => { void poll(current) }, STACK_CONFLICT_AGENT_POLL_MS)
}

async function poll(current: number): Promise<void> {
  const id = runId.value
  if (current !== generation || id === null) return
  try {
    const result = await commands.getAgentRun(id)
    if (current !== generation || result.status === 'error') {
      if (current === generation) { busy.value = false; error.value = copy.failed }
      return
    }
    const run: AgentRun = result.data
    if (run.state === 'completed') {
      const proposal = await commands.getConflictAgentProposal(
        { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, id,
      )
      if (current !== generation) return
      if (proposal.status === 'error') {
        busy.value = false
        if (proposal.error.refusal?.kind === 'conflictAgent' && proposal.error.refusal.reason === 'unavailable') {
          available.value = false
          resourceUnavailable.value = true
          return
        }
        error.value = copy.failed
        return
      }
      draft.value = proposal.data
      busy.value = false
      return
    }
    if (run.state === 'failed' || run.state === 'cancelled' || run.state === 'recoveryBlocked') {
      busy.value = false
      error.value = copy.failed
      return
    }
    schedulePoll(current)
  } catch {
    if (current === generation) { busy.value = false; error.value = copy.failed }
  }
}

async function start(): Promise<void> {
  const selected = account.value
  if (!available.value || busy.value || selected === null) return
  busy.value = true
  error.value = null
  notice.value = null
  const current = generation
  try {
    const result = await commands.dispatchConflictAgent(
      { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, selected.id, selected.model,
    )
    if (current !== generation) return
    if (result.status === 'error') {
      busy.value = false
      if (result.error.refusal?.kind === 'conflictAgent' && result.error.refusal.reason === 'unavailable') {
        available.value = false
        resourceUnavailable.value = true
        return
      }
      error.value = copy.failed
      return
    }
    runId.value = result.data.runId
    schedulePoll(current)
  } catch {
    if (current === generation) { busy.value = false; error.value = copy.failed }
  }
}

async function accept(): Promise<void> {
  const id = runId.value
  if (id === null || draft.value === null || busy.value) return
  busy.value = true
  error.value = null
  const current = generation
  try {
    const result = await commands.acceptConflictAgentProposal(
      { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, id, true,
    )
    if (current !== generation) return
    busy.value = false
    if (result.status === 'error') {
      if (result.error.refusal?.kind === 'conflictAgent' && result.error.refusal.reason === 'unavailable') {
        available.value = false
        resourceUnavailable.value = true
        return
      }
      error.value = copy.failed
      return
    }
    draft.value = null
    runId.value = null
    notice.value = copy.applied
    applied.value = true
    emit('applied')
  } catch {
    if (current === generation) { busy.value = false; error.value = copy.failed }
  }
}

async function reject(): Promise<void> {
  const id = runId.value
  if (id === null || draft.value === null || busy.value) return
  busy.value = true
  error.value = null
  const current = generation
  try {
    const result = await commands.discardConflictAgentProposal(
      props.repoPath, props.operationId, props.branchName, id,
    )
    if (current !== generation) return
    busy.value = false
    if (result.status === 'error') {
      if (result.error.refusal?.kind === 'conflictAgent' && result.error.refusal.reason === 'unavailable') {
        available.value = false
        resourceUnavailable.value = true
        return
      }
      error.value = copy.failed
      return
    }
    draft.value = null
    runId.value = null
  } catch {
    if (current === generation) { busy.value = false; error.value = copy.failed }
  }
}

function resolutionLabel(resolution: ConflictResolution): string {
  switch (resolution.choice.kind) {
    case 'ours': return copy.ours
    case 'theirs': return copy.theirs
    case 'merged': return copy.merged
  }
}

function mergedPreview(resolution: ConflictResolution): string | null {
  if (resolution.choice.kind !== 'merged') return null
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(resolution.choice.content))
  } catch {
    return copy.binary(resolution.choice.content.length)
  }
}
</script>

<template>
  <section v-if="showHook" data-stack-conflict-agent class="mt-gc-8 rounded-gc-6 border border-bd p-gc-8">
    <GcButton v-if="draft === null && !applied && (available || busy)" data-stack-conflict-agent-start :disabled="busy" @click="start">
      {{ busy ? copy.running : copy.start }}
    </GcButton>
    <template v-else-if="draft !== null">
      <h4 class="text-gc-12">{{ copy.draft }}</h4>
      <ul>
        <li v-for="resolution in draft.resolutions" :key="resolution.path" class="border-b border-bd py-gc-4 text-gc-11_5">
          <strong class="font-mono">{{ resolution.path }}</strong>
          <span class="ml-gc-8">{{ resolutionLabel(resolution) }}</span>
          <pre v-if="mergedPreview(resolution) !== null" class="mt-gc-4 max-h-48 overflow-auto whitespace-pre-wrap">{{ mergedPreview(resolution) }}</pre>
        </li>
      </ul>
      <div class="mt-gc-8 flex gap-gc-8">
        <GcButton data-stack-conflict-agent-accept variant="primary" :disabled="busy" @click="accept">{{ copy.accept }}</GcButton>
        <GcButton data-stack-conflict-agent-reject :disabled="busy" @click="reject">{{ copy.reject }}</GcButton>
      </div>
    </template>
    <GcMessageRelay v-if="error" :message="error" />
    <GcMessageRelay v-if="notice" severity="info" :message="notice" />
  </section>
</template>
