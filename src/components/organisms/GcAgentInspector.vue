<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { AGENT_MAP_COPY, AGENT_MAP_LAYOUT, AGENT_RUN_COPY, AGENT_WORKBENCH_COPY, agentRunGroup } from '@/constants/agentRuns'
import type { StatusTone } from '@/constants/shell'
import type { AgentRun, AgentRunDetail, AgentWorktreeOwnership } from '@/types/generated/bindings'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'

const props = defineProps<{
  run: AgentRun | null
  detail: AgentRunDetail | null
  historyPhase: 'loading' | 'ready' | 'unavailable' | 'error'
  runUnavailable: boolean
  owners: readonly AgentWorktreeOwnership[]
}>()
const emit = defineEmits<{ openWorkbench: [] }>()
const visibleDetail = computed(() => props.historyPhase === 'ready' && props.detail?.run.runId === props.run?.runId
  ? props.detail : null)
const latestStep = computed(() => visibleDetail.value?.steps.at(-1) ?? null)
const partialSteps = computed(() => visibleDetail.value !== null && visibleDetail.value.nextStepSequence !== null)
const currentStepLabel = computed(() => partialSteps.value ? AGENT_WORKBENCH_COPY.currentStepLoaded : AGENT_MAP_COPY.currentStep)
const latestEventLabel = computed(() => partialSteps.value ? AGENT_MAP_COPY.latestLoadedEvent : AGENT_MAP_COPY.latestEvent)
const latestEventText = computed(() => {
  const step = latestStep.value
  if (step !== null) return `${step.kind} · ${step.state}`
  return partialSteps.value ? AGENT_WORKBENCH_COPY.noUpdateLoaded : AGENT_MAP_COPY.noActivity
})
const ownership = computed(() => props.owners.find(row => row.worktree.path === props.run?.worktreePath) ?? null)
const leaseHolder = computed(() => ownership.value?.owner?.runId ?? null)
const worktreeAvailable = computed(() => visibleDetail.value?.worktreeAvailability === 'available'
  && ownership.value?.availability === 'available')
const tone = computed<StatusTone>(() => {
  if (props.run?.state === 'completed') return 'success'
  if (props.run?.state === 'failed' || props.run?.state === 'recoveryBlocked') return 'danger'
  if (props.run?.state === 'running') return 'warning'
  return 'neutral'
})
</script>

<template>
  <aside class="agents-map-inspector" data-ui="agent-workspace.map.inspector">
    <GcSectionHeader variant="panel" as="h4" :title="AGENT_WORKBENCH_COPY.mapInspector" class="mb-gc-12" />
    <div v-if="runUnavailable" />
    <template v-else-if="run !== null">
      <GcStatusPill :tone="tone" :label="AGENT_RUN_COPY.groups[agentRunGroup(run.state)]" />
      <h3>{{ run.displayName ?? AGENT_WORKBENCH_COPY.runTitle(AGENT_WORKBENCH_COPY.runKinds[run.kind], run.runId.slice(0, AGENT_MAP_LAYOUT.shortId)) }}</h3>
      <p v-if="run.provider !== null">{{ AGENT_WORKBENCH_COPY.provider }}: {{ run.provider }} · {{ run.runId }}</p>
      <p v-if="run.ticketRef !== null">{{ AGENT_WORKBENCH_COPY.ticket }}: {{ run.ticketRef }}</p>
      <p v-if="run.state === 'queued' && visibleDetail?.repositoryConflictRunId != null" data-ui="agent-workspace.map.repository-conflict">{{ AGENT_MAP_COPY.repositoryConflict }}: {{ visibleDetail.repositoryConflictRunId }}</p>
      <p v-if="visibleDetail !== null" data-ui="agent-workspace.map.current-step">{{ currentStepLabel }}:
        {{ latestStep?.kind ?? '' }}</p>
      <GcSectionHeader v-if="visibleDetail !== null" variant="eyebrow" as="h5" :title="latestEventLabel" class="mt-gc-16" />
      <div v-if="historyPhase === 'unavailable' || historyPhase === 'error' || (historyPhase === 'ready' && visibleDetail === null)" />
      <p v-else-if="visibleDetail !== null" data-ui="agent-workspace.map.latest-event">{{ latestEventText }}</p>
      <template v-if="visibleDetail !== null">
        <GcSectionHeader variant="eyebrow" as="h5" :title="AGENT_MAP_COPY.worktree" class="mt-gc-16" />
        <p v-if="run.worktreePath !== null && worktreeAvailable" :title="visibleRepositoryText(run.worktreePath)">{{ visibleRepositoryText(run.worktreePath) }}</p>
      </template>
      <p>{{ AGENT_MAP_COPY.leaseHolder }}: {{ leaseHolder ?? AGENT_MAP_COPY.noLease }}</p>
      <GcButton size="row" @click="emit('openWorkbench')">{{ AGENT_WORKBENCH_COPY.openWorkbench }}</GcButton>
    </template>
    <GcEmptyState v-else icon="agents" :line="AGENT_MAP_COPY.selectNode" />
  </aside>
</template>

<style scoped>
.agents-map-inspector { width: var(--gc-size-260); flex: none; padding: var(--gc-size-16); border-left: var(--gc-size-1) solid var(--gc-bd); overflow: auto; }
.agents-map-inspector h3 { margin: var(--gc-size-12) 0; overflow-wrap: anywhere; }
.agents-map-inspector p { overflow-wrap: anywhere; color: var(--gc-tx3); margin: var(--gc-size-8) 0; }
</style>
