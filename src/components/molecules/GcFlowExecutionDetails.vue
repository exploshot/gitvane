<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcDefinitionList from '@/components/atoms/GcDefinitionList.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { FLOW_CHECKPOINT_STATES, FLOW_COPY, FLOW_FAILURE_STATES, FLOW_TERMINAL_STATES } from '@/constants/flows'
import type { StatusTone } from '@/constants/shell'
import type { AgentRunId, FlowExecution } from '@/types/generated/bindings'

const props = defineProps<{ execution: FlowExecution; selectedNodeId: string | null; checkpointPending: boolean; canResume: boolean }>()
const emit = defineEmits<{ selectNode: [id: string]; checkpoint: [action: 'approve' | 'reject' | 'stop', nodeId: string, revision: number]; openRun: [id: AgentRunId] }>()
const tone = computed<StatusTone>(() => FLOW_FAILURE_STATES.has(props.execution.state) ? 'danger'
  : props.execution.state === 'completed' ? 'success' : props.execution.state === 'stopped' ? 'neutral' : 'info')
const entries = computed(() => [
  { id: 'package', label: FLOW_COPY.packageTitle, value: props.execution.package.title },
  { id: 'version', label: FLOW_COPY.versionDetails, value: FLOW_COPY.pinnedVersion(props.execution.version) },
  { id: 'branch', label: FLOW_COPY.targetBranch, value: props.execution.package.targetBranch },
  { id: 'started', label: FLOW_COPY.startedAt, value: new Date(props.execution.createdAtMs).toLocaleString() },
  { id: 'duration', label: FLOW_COPY.duration, value: FLOW_COPY.durationSeconds(Math.floor(Math.max(0,
    props.execution.updatedAtMs - props.execution.createdAtMs) / MILLISECONDS_PER_SECOND)) },
])
const selectedNode = computed(() => props.execution.nodes.find(node => node.nodeId === props.selectedNodeId) ?? null)
const selectedEvents = computed(() => props.execution.events.filter(event => event.nodeId === props.selectedNodeId))
function emitCheckpoint(event: MouseEvent, action: 'approve' | 'reject' | 'stop', nodeId: string): void {
  if (event.detail > 1) return
  emit('checkpoint', action, nodeId, props.execution.revision)
}
function visibleOutcome(outcome: string | null): string | null {
  return outcome === null ? null : FLOW_COPY.outcomeNames[outcome] ?? null
}
</script>

<template>
  <div class="flow-execution-details" data-ui="flow.execution-panel">
    <GcStatusPill :tone="tone" :label="FLOW_COPY.executionStates[execution.state]" />
    <GcDefinitionList section-id="flow-execution" :entries="entries" />
    <GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.eventTimeline" />
    <ol class="flow-node-trail" data-ui="flow.event-timeline">
      <li v-for="event in execution.events" :key="event.sequence" :class="{ current: selectedNodeId === event.nodeId }">
        <GcButton size="content" variant="ghost" @click="emit('selectNode', event.nodeId)">
          {{ event.sequence }} · {{ execution.definition.nodes.find(node => node.id === event.nodeId)?.label ?? event.nodeId }} · {{ FLOW_COPY.nodeStates[event.state] }} · {{ FLOW_COPY.attempt }} {{ event.attempt }} · {{ new Date(event.atMs).toLocaleString() }}
          <span v-if="visibleOutcome(event.outcome) !== null"> · {{ FLOW_COPY.outcomeLabel }}: {{ visibleOutcome(event.outcome) }}</span>
        </GcButton>
      </li>
    </ol>
    <template v-if="selectedNode">
      <GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.nodeData" />
      <p data-ui="flow.node-data">{{ selectedNode.nodeId }} · {{ FLOW_COPY.nodeStates[selectedNode.state] }}</p>
      <p>{{ FLOW_COPY.packageBriefLabel }} · {{ execution.package.brief }}</p>
      <div><GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.suppliedPlan" />
        <p v-if="execution.plan.length === 0">{{ FLOW_COPY.noPlan }}</p>
        <ol v-else><li v-for="(item, index) in execution.plan" :key="index">{{ item }}</li></ol>
      </div>
      <div v-if="selectedNode.agentRunIds.length"><GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.agentRuns" />
        <GcButton v-for="id in selectedNode.agentRunIds" :key="id" size="content" variant="ghost" @click="emit('openRun', id as AgentRunId)">{{ id }} · {{ FLOW_COPY.openWorkbench }}</GcButton>
      </div>
      <p v-if="selectedNode.localPullRequestIds.length">{{ FLOW_COPY.localPullRequests }} · {{ selectedNode.localPullRequestIds.join(', ') }}</p>
      <p v-if="selectedNode.reviewVerdicts.length">{{ FLOW_COPY.reviewVerdicts }} · {{ selectedNode.reviewVerdicts.join(', ') }}</p>
      <p v-if="selectedNode.gateResults.length">{{ FLOW_COPY.gateResults }} · {{ selectedNode.gateResults.join(', ') }}</p>
      <div data-ui="flow.node-events"><GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.nodeEvents" />
        <ol><li v-for="event in selectedEvents" :key="event.sequence">
          {{ event.sequence }} · {{ FLOW_COPY.nodeStates[event.state] }} · {{ FLOW_COPY.attempt }} {{ event.attempt }}
          <span v-if="visibleOutcome(event.outcome) !== null"> · {{ FLOW_COPY.outcomeLabel }}: {{ visibleOutcome(event.outcome) }}</span>
        </li></ol>
      </div>
      <div v-if="execution.currentNodeId === selectedNode.nodeId && !FLOW_TERMINAL_STATES.has(execution.state)" class="flow-checkpoint-actions">
        <GcButton v-if="canResume" :disabled="checkpointPending" data-ui="flow.checkpoint-resume" @click="emitCheckpoint($event, 'approve', selectedNode.nodeId)">{{ FLOW_COPY.resume }}</GcButton>
        <template v-else-if="FLOW_CHECKPOINT_STATES.has(execution.state)">
          <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-approve" @click="emitCheckpoint($event, 'approve', selectedNode.nodeId)">{{ FLOW_COPY.approve }}</GcButton>
          <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-reject" @click="emitCheckpoint($event, 'reject', selectedNode.nodeId)">{{ FLOW_COPY.reject }}</GcButton>
        </template>
        <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-stop" @click="emitCheckpoint($event, 'stop', selectedNode.nodeId)">{{ FLOW_COPY.stop }}</GcButton>
      </div>
    </template>
  </div>
</template>

<style scoped>
.flow-execution-details { display: grid; justify-items: start; gap: var(--gc-size-16); overflow-wrap: anywhere; }
.flow-node-trail { width: 100%; }
.flow-node-trail li.current { background: var(--gc-acbg); }
.flow-node-trail button { width: 100%; text-align: left; padding: var(--gc-size-8); }
.flow-checkpoint-actions { display: flex; flex-wrap: wrap; gap: var(--gc-size-8); }
</style>
