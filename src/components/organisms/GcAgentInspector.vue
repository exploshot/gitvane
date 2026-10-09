<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { AGENT_MAP_COPY, AGENT_MAP_LAYOUT, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY } from '@/constants/agentRuns'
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
const latestStep = computed(() => props.detail?.steps.at(-1) ?? null)
const ownership = computed(() => props.owners.find(row => row.worktree.path === props.run?.worktreePath) ?? null)
const leaseHolder = computed(() => ownership.value?.owner?.runId ?? null)
const worktreeAvailable = computed(() => props.detail?.worktreeAvailability === 'available'
  && ownership.value?.availability === 'available')
const tone = computed<StatusTone>(() => {
  if (props.run?.state === 'completed') return 'passed'
  if (props.run?.state === 'failed' || props.run?.state === 'recoveryBlocked') return 'failed'
  if (props.run?.state === 'running') return 'running'
  return 'neutral'
})
</script>

<template>
  <aside class="agents-map-inspector" data-ui="agent-workspace.map.inspector">
    <h4>{{ AGENT_WORKBENCH_COPY.mapInspector }}</h4>
    <GcEmptyState v-if="runUnavailable" icon="warning" :line="AGENT_WORKSPACE_COPY.selectedRunUnavailable" />
    <template v-else-if="run !== null">
      <GcStatusPill :tone="tone" :label="run.state" />
      <h3>{{ AGENT_WORKBENCH_COPY.runKinds[run.kind] }} · {{ run.runId.slice(0, AGENT_MAP_LAYOUT.shortId) }}</h3>
      <p>{{ AGENT_MAP_COPY.providerUnavailable }} · {{ run.runId }}</p>
      <p>{{ AGENT_MAP_COPY.ticketUnavailable }} · {{ AGENT_MAP_COPY.currentStep }}:
        {{ latestStep?.kind ?? AGENT_WORKBENCH_COPY.unknown }}</p>
      <h5 v-if="historyPhase !== 'loading'">{{ AGENT_MAP_COPY.latestEvent }}</h5>
      <GcEmptyState v-if="historyPhase === 'unavailable' || historyPhase === 'error'" icon="warning" :line="AGENT_WORKSPACE_COPY.unavailable" />
      <p v-else-if="historyPhase === 'ready'">{{ latestStep === null ? AGENT_MAP_COPY.noActivity : `${latestStep.kind} · ${latestStep.state}` }}</p>
      <h5>{{ AGENT_MAP_COPY.worktree }}</h5>
      <p v-if="run.worktreePath !== null && worktreeAvailable" :title="visibleRepositoryText(run.worktreePath)">{{ visibleRepositoryText(run.worktreePath) }}</p>
      <p v-else>{{ AGENT_MAP_COPY.unavailableWorktree }}</p>
      <p>{{ AGENT_MAP_COPY.leaseHolder }}: {{ leaseHolder ?? AGENT_MAP_COPY.noLease }}</p>
      <GcButton size="row" @click="emit('openWorkbench')">{{ AGENT_WORKBENCH_COPY.openWorkbench }}</GcButton>
    </template>
    <GcEmptyState v-else icon="agents" :line="AGENT_MAP_COPY.selectNode" />
  </aside>
</template>

<style scoped>
.agents-map-inspector { width: var(--gc-size-260); flex: none; padding: var(--gc-size-16); border-left: var(--gc-size-1) solid var(--gc-bd); overflow: auto; }
.agents-map-inspector h4 { font-size: var(--gc-size-13); font-weight: 650; margin-bottom: var(--gc-size-12); }
.agents-map-inspector h3 { margin: var(--gc-size-12) 0; overflow-wrap: anywhere; }
.agents-map-inspector h5 { margin-top: var(--gc-size-16); font-weight: 650; }
.agents-map-inspector p { overflow-wrap: anywhere; color: var(--gc-tx3); margin: var(--gc-size-8) 0; }
</style>
