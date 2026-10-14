<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { getAgentRunDetail, getModelPoolObservability, readAgentArtifactChunk } from '@/api/agentRuns'
import {
  AGENT_HISTORY_CHUNK_MAX_BYTES, AGENT_HISTORY_DOWNLOAD_URL_LIFETIME_MS,
  AGENT_HISTORY_MAX_ARTIFACT_BYTES, AGENT_POOL_OBSERVABILITY_REFRESH_MS, AGENT_RUN_COPY,
} from '@/constants/agentRuns'
import { UI_LOCALE } from '@/constants/locale'
import type { AgentArtifact, AgentRunDetail, AgentRunId, LimitSignal, ModelPoolObservability } from '@/types/generated/bindings'

const props = defineProps<{ runId: AgentRunId; revision: number }>()
const emit = defineEmits<{ state: [value: { phase: 'loading' | 'ready' | 'unavailable' | 'error'; detail: AgentRunDetail | null }] }>()
const detail = ref<AgentRunDetail | null>(null)
const backgroundTasks = useBackgroundTasksStore()
const messages = useMessagesStore()
watch(detail, value => {
  if (value === null) return
  if (value.worktreeAvailability === 'removed' || value.worktreeAvailability === 'missing' || value.worktreeAvailability === 'unavailable') {
    backgroundTasks.warn({ kind: 'agentRuns', subject: AGENT_RUN_COPY.history,
      identityKey: `${value.run.runId}:worktree` },
    value.worktreeAvailability === 'removed' ? AGENT_RUN_COPY.worktreeRemoved : AGENT_RUN_COPY.worktreeMissing)
  }
})
const phase = ref<'loading' | 'ready' | 'unavailable' | 'error'>('loading')
const loadingMore = ref(false)
const error = ref<string | null>(null)
const downloading = ref<string | null>(null)
const pool = ref<ModelPoolObservability | null>(null)
const poolPhase = ref<'loading' | 'ready' | 'unavailable'>('loading')
const availablePool = computed(() => {
  const value = pool.value
  return value !== null && value !== 'unavailable' ? value.available : null
})
const capacitySeries = computed(() => [...(availablePool.value?.capacity ?? [])].reverse())
let generation = 0
let poolGeneration = 0
let poolPendingGeneration: number | null = null
let poolReloadQueued = false
let historyReloadInFlight = false
let historyReloadQueued = false
let disposed = false
let poolRefreshTimer: ReturnType<typeof setInterval> | null = null

function formatTime(value: number | null): string {
  if (value === null) return AGENT_RUN_COPY.poolUnknown
  const date = new Date(value)
  return Number.isFinite(date.getTime()) ? date.toLocaleString(UI_LOCALE) : AGENT_RUN_COPY.poolUnknown
}

function formatReset(reset: LimitSignal['reset']): string {
  if (reset === 'absent') return AGENT_RUN_COPY.poolResetAbsent
  if ('stated' in reset) return `${AGENT_RUN_COPY.poolResetStated}: ${formatTime(reset.stated.atMs)}`
  return `${AGENT_RUN_COPY.poolResetEstimated}: ${formatTime(reset.estimated.atMs)}`
}

async function loadPool(reset = true): Promise<void> {
  if (poolPendingGeneration !== null) {
    if (reset) {
      poolReloadQueued = true
      pool.value = null
      poolPhase.value = 'loading'
    }
    return
  }
  const current = ++poolGeneration
  const runId = props.runId
  const revision = props.revision
  poolPendingGeneration = current
  if (reset) {
    pool.value = null
    poolPhase.value = 'loading'
  }
  try {
    const result = await getModelPoolObservability(runId)
    if (current !== poolGeneration || runId !== props.runId || revision !== props.revision || poolReloadQueued) return
    pool.value = result
    poolPhase.value = result === 'unavailable' ? 'unavailable' : 'ready'
  } catch {
    if (current !== poolGeneration || runId !== props.runId || revision !== props.revision || poolReloadQueued) return
    pool.value = null
    poolPhase.value = 'unavailable'
  } finally {
    if (poolPendingGeneration === current) poolPendingGeneration = null
    if (poolReloadQueued && !disposed) {
      poolReloadQueued = false
      void loadPool()
    }
  }
}
useBackgroundStatusTask({ kind: 'component-progress', active: () => phase.value === 'loading',
  subject: () => AGENT_RUN_COPY.historyLoading, identityKey: () => props.runId,
  failure: () => error.value })

async function load(reset = true): Promise<void> {
  if (!reset && (loadingMore.value || detail.value === null)) return
  const current = ++generation
  const runId = props.runId
  const revision = props.revision
  if (reset) {
    loadingMore.value = false
    detail.value = null
    phase.value = 'loading'
    emit('state', { phase: 'loading', detail: null })
  } else loadingMore.value = true
  error.value = null
  try {
    const currentDetail = detail.value
    const lastStep = currentDetail === null ? undefined : currentDetail.steps[currentDetail.steps.length - 1]
    const lastArtifact = currentDetail === null ? undefined : currentDetail.artifacts[currentDetail.artifacts.length - 1]
    const page = await getAgentRunDetail(
      runId,
      reset ? null : currentDetail?.nextStepSequence ?? lastStep?.sequence ?? null,
      reset ? null : currentDetail?.nextArtifactId ?? lastArtifact?.id ?? null,
    )
    if (current !== generation || runId !== props.runId || revision !== props.revision) return
    detail.value = reset || detail.value === null ? page : {
      ...page,
      steps: [...detail.value.steps, ...page.steps],
      artifacts: [...detail.value.artifacts, ...page.artifacts],
    }
    phase.value = 'ready'
    emit('state', { phase: 'ready', detail: detail.value })
  } catch (reason) {
    if (current !== generation || runId !== props.runId || revision !== props.revision) return
    const code = typeof reason === 'object' && reason !== null && 'ipcError' in reason
      ? (reason.ipcError as { code?: string }).code : null
    error.value = reason instanceof Error ? reason.message : AGENT_RUN_COPY.historyFailed
    phase.value = code === 'agent_run_not_found' ? 'unavailable'
      : !reset && detail.value !== null ? 'ready' : 'error'
    emit('state', { phase: phase.value, detail: detail.value })
  } finally {
    if (current === generation) loadingMore.value = false
  }
}

async function reloadHistory(): Promise<void> {
  if (historyReloadInFlight) {
    historyReloadQueued = true
    return
  }
  historyReloadInFlight = true
  try {
    await load()
  } finally {
    historyReloadInFlight = false
    if (historyReloadQueued && !disposed) {
      historyReloadQueued = false
      void reloadHistory()
    }
  }
}

defineExpose({ loadMore: () => load(false), loadingMore })

async function download(artifact: AgentArtifact): Promise<void> {
  if (downloading.value !== null) return
  downloading.value = artifact.id
  error.value = null
  try {
    if (artifact.sizeBytes > AGENT_HISTORY_MAX_ARTIFACT_BYTES) throw new RangeError(AGENT_RUN_COPY.downloadFailed)
    const bytes: number[] = []
    let offset = 0
    while (offset < artifact.sizeBytes) {
      const chunk = await readAgentArtifactChunk(artifact.id, offset, AGENT_HISTORY_CHUNK_MAX_BYTES)
      if (chunk.bytes.length === 0) throw new RangeError(AGENT_RUN_COPY.downloadFailed)
      bytes.push(...chunk.bytes)
      offset += chunk.bytes.length
      if (chunk.eof && offset !== artifact.sizeBytes) throw new RangeError(AGENT_RUN_COPY.downloadFailed)
    }
    if (artifact.sizeBytes === 0) await readAgentArtifactChunk(artifact.id, 0)
    const url = URL.createObjectURL(new Blob([new Uint8Array(bytes)]))
    const anchor = document.createElement('a')
    anchor.href = url
    anchor.download = artifact.id
    document.body.append(anchor)
    anchor.click()
    anchor.remove()
    setTimeout(() => URL.revokeObjectURL(url), AGENT_HISTORY_DOWNLOAD_URL_LIFETIME_MS)
  } catch {
    messages.add({ key: `${props.runId}:artifact:${artifact.id}`, severity: 'error',
      source: AGENT_RUN_COPY.history, text: AGENT_RUN_COPY.downloadFailed })
  } finally {
    downloading.value = null
  }
}

watch(() => [props.runId, props.revision] as const, () => {
  void reloadHistory()
  void loadPool()
}, { immediate: true })
onMounted(() => {
  poolRefreshTimer = setInterval(() => { void loadPool(false) }, AGENT_POOL_OBSERVABILITY_REFRESH_MS)
})
onBeforeUnmount(() => {
  disposed = true
  generation += 1
  poolGeneration += 1
  if (poolRefreshTimer !== null) clearInterval(poolRefreshTimer)
})
</script>

<template>
  <GcSurface variant="island" class="p-gc-14" data-ui="agent-history.panel">
    <GcSectionHeader variant="panel" :title="AGENT_RUN_COPY.history" />
    <div v-if="phase === 'loading'" />
    <div v-else-if="phase === 'unavailable'" />
    <div v-else-if="phase === 'error'" data-ui="agent-history.error">
      <GcButton @click="load()">{{ AGENT_RUN_COPY.historyRetry }}</GcButton>
    </div>
    <div v-else-if="detail" data-ui="agent-history.ready">
      <p class="text-gc-12 text-tx2">{{ detail.run.state === 'failed' || detail.run.state === 'recoveryBlocked' ? '' : detail.run.state }} · {{ detail.run.runId }}</p>
      <GcSectionHeader variant="eyebrow" as="h3" :title="AGENT_RUN_COPY.steps" class="mt-gc-12" />
      <GcEmptyState v-if="detail.steps.length === 0" icon="agents" :line="AGENT_RUN_COPY.noSteps" />
      <ol v-else data-ui="agent-history.steps">
        <li v-for="step in detail.steps" :key="step.sequence" class="py-gc-4 text-gc-12">
          {{ step.sequence }} · {{ step.kind }} · {{ step.state === 'failed' ? '' : step.state }}
        </li>
      </ol>
      <GcSectionHeader variant="eyebrow" as="h3" :title="AGENT_RUN_COPY.artifacts" class="mt-gc-12" />
      <GcEmptyState v-if="detail.artifacts.length === 0" icon="file" :line="AGENT_RUN_COPY.noArtifacts" />
      <ul v-else data-ui="agent-history.artifacts">
        <li v-for="artifact in detail.artifacts" :key="artifact.id" class="py-gc-4 text-gc-12">
          {{ artifact.kind }} · {{ artifact.sizeBytes }} B · SHA-256 {{ artifact.sha256Hex }}
          <GcButton size="row" :disabled="downloading !== null" @click="download(artifact)">{{ AGENT_RUN_COPY.downloadArtifact }}</GcButton>
        </li>
      </ul>
      <GcButton v-if="detail.nextStepSequence !== null || detail.nextArtifactId !== null" :disabled="loadingMore" @click="load(false)">{{ AGENT_RUN_COPY.moreHistory }}</GcButton>
    </div>
    <section class="mt-gc-12" data-ui="agent-history.pool">
      <GcSectionHeader variant="eyebrow" as="h3" :title="AGENT_RUN_COPY.poolHistory" />
      <GcEmptyState v-if="poolPhase === 'loading'" icon="spinner" :line="AGENT_RUN_COPY.poolLoading" />
      <div v-else-if="poolPhase === 'unavailable'" data-ui="agent-history.pool-unavailable">
        <GcButton size="row" @click="loadPool()">{{ AGENT_RUN_COPY.poolRetry }}</GcButton>
      </div>
      <div v-else-if="availablePool" data-ui="agent-history.pool-ready">
        <GcSectionHeader variant="eyebrow" as="h4" :title="AGENT_RUN_COPY.poolBindings" class="mt-gc-12" />
        <GcEmptyState v-if="availablePool.bindings.length === 0" icon="agents" :line="AGENT_RUN_COPY.poolNoBindings" />
        <ol v-else data-ui="agent-history.pool-bindings">
          <li v-for="binding in availablePool.bindings" :key="binding.generation" class="border-b border-bd py-gc-8 text-gc-12">
            <p class="font-semibold">{{ AGENT_RUN_COPY.poolBinding }} {{ binding.generation }} · {{ binding.accountId }}</p>
            <p>{{ AGENT_RUN_COPY.poolLane }}: {{ binding.lane === null ? AGENT_RUN_COPY.poolUnknown : AGENT_RUN_COPY.poolLanes[binding.lane] }} · {{ AGENT_RUN_COPY.poolVendor }}: {{ binding.vendor ?? AGENT_RUN_COPY.poolUnknown }}</p>
            <p>{{ AGENT_RUN_COPY.poolModel }}: {{ binding.model ?? AGENT_RUN_COPY.poolUnknown }} · {{ AGENT_RUN_COPY.poolVersion }}: {{ binding.version ?? AGENT_RUN_COPY.poolUnknown }}</p>
            <p>{{ AGENT_RUN_COPY.poolTaken }}: {{ formatTime(binding.takenAtMs) }} · {{ AGENT_RUN_COPY.poolReleased }}: {{ binding.releasedAtMs === null && binding.takenAtMs !== null ? AGENT_RUN_COPY.poolActive : formatTime(binding.releasedAtMs) }}</p>
            <p v-if="binding.limitSignal" :data-ui="`agent-history.pool-limit.${binding.generation}`">
              {{ binding.limitOutcome === null ? AGENT_RUN_COPY.poolLimitRecorded : AGENT_RUN_COPY.poolLimitOutcomes[binding.limitOutcome] }}: {{ AGENT_RUN_COPY.poolLimitKinds[binding.limitSignal.kind] }} · {{ AGENT_RUN_COPY.poolLimitSource }}: {{ binding.limitSignal.source }} · {{ AGENT_RUN_COPY.poolReset }}: {{ formatReset(binding.limitSignal.reset) }}
            </p>
          </li>
        </ol>
        <GcSectionHeader variant="eyebrow" as="h4" :title="AGENT_RUN_COPY.poolAccounts" class="mt-gc-12" />
        <GcEmptyState v-if="availablePool.accounts.length === 0" icon="agents" :line="AGENT_RUN_COPY.poolNoAccounts" />
        <ul v-else data-ui="agent-history.pool-accounts">
          <li v-for="account in availablePool.accounts" :key="account.accountId" class="border-b border-bd py-gc-8 text-gc-12">
            <p class="font-semibold">{{ account.accountId }}</p>
            <p>{{ AGENT_RUN_COPY.poolWindowStart }}: {{ formatTime(account.windowStartMs) }} · {{ AGENT_RUN_COPY.poolLeases }}: {{ account.leaseCount }}</p>
            <p>{{ AGENT_RUN_COPY.poolObservedReset }}: {{ formatTime(account.observedResetAtMs) }}</p>
          </li>
        </ul>
        <GcSectionHeader variant="eyebrow" as="h4" :title="AGENT_RUN_COPY.poolCapacity" class="mt-gc-12" />
        <GcEmptyState v-if="capacitySeries.length === 0" icon="clock" :line="AGENT_RUN_COPY.poolNoCapacity" />
        <ol v-else class="max-h-72 overflow-auto" data-ui="agent-history.pool-capacity">
          <li v-for="(sample, index) in capacitySeries" :key="index" class="py-gc-4 text-gc-12">
            <time>{{ formatTime(sample.observedAtMs) }}</time> · {{ AGENT_RUN_COPY.poolEligible }}: {{ sample.eligibleSlots }} · {{ AGENT_RUN_COPY.poolCooling }}: {{ sample.coolingSlots }}
          </li>
        </ol>
      </div>
    </section>
  </GcSurface>
</template>
