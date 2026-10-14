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
const emit = defineEmits<{ selectNode: [id: string]; checkpoint: [action: 'approve' | 'reject' | 'stop', nodeId: string]; openRun: [id: AgentRunId] }>()
const tone = computed<StatusTone>(() => FLOW_FAILURE_STATES.has(props.execution.state) ? 'danger'
  : props.execution.state === 'completed' ? 'success' : props.execution.state === 'stopped' ? 'neutral' : 'info')
const entries = computed(() => [
  { id: 'package', label: FLOW_COPY.packageTitle, value: props.execution.package.title },
  { id: 'started', label: FLOW_COPY.startedAt, value: new Date(props.execution.createdAtMs).toLocaleString() },
  { id: 'duration', label: FLOW_COPY.duration, value: FLOW_COPY.durationSeconds(Math.floor(Math.max(0,
    props.execution.updatedAtMs - props.execution.createdAtMs) / MILLISECONDS_PER_SECOND)) },
])
const selectedNode = computed(() => props.execution.nodes.find(node => node.nodeId === props.selectedNodeId) ?? null)
</script>

<template>
  <div class="flow-execution-details" data-ui="flow.execution-panel">
    <GcStatusPill :tone="tone" :label="FLOW_COPY.executionStates[execution.state]" />
    <GcDefinitionList section-id="flow-execution" :entries="entries" />
    <GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.nodeTrail" />
    <ol class="flow-node-trail">
      <li v-for="event in execution.events" :key="event.sequence" :class="{ current: selectedNodeId === event.nodeId }">
        <GcButton size="content" variant="ghost" @click="emit('selectNode', event.nodeId)">
          {{ event.sequence }} · {{ execution.definition.nodes.find(node => node.id === event.nodeId)?.label ?? event.nodeId }} · {{ event.state === 'failed' ? event.state : event.outcome ?? event.state }}
        </GcButton>
      </li>
    </ol>
    <template v-if="selectedNode">
      <GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.nodeData" />
      <p>{{ selectedNode.nodeId }} · {{ selectedNode.state }}</p>
      <div v-if="selectedNode.agentRunIds.length"><GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.agentRuns" />
        <GcButton v-for="id in selectedNode.agentRunIds" :key="id" size="content" variant="ghost" @click="emit('openRun', id as AgentRunId)">{{ id }}</GcButton>
      </div>
      <p v-if="selectedNode.localPullRequestIds.length">{{ FLOW_COPY.localPullRequests }} · {{ selectedNode.localPullRequestIds.join(', ') }}</p>
      <p v-if="selectedNode.reviewVerdicts.length">{{ FLOW_COPY.reviewVerdicts }} · {{ selectedNode.reviewVerdicts.join(', ') }}</p>
      <p v-if="selectedNode.gateResults.length">{{ FLOW_COPY.gateResults }} · {{ selectedNode.gateResults.join(', ') }}</p>
      <div v-if="execution.currentNodeId === selectedNode.nodeId && !FLOW_TERMINAL_STATES.has(execution.state)" class="flow-checkpoint-actions">
        <GcButton v-if="canResume" :disabled="checkpointPending" data-ui="flow.checkpoint-resume" @click="emit('checkpoint', 'approve', selectedNode.nodeId)">{{ FLOW_COPY.resume }}</GcButton>
        <template v-else-if="FLOW_CHECKPOINT_STATES.has(execution.state)">
          <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-approve" @click="emit('checkpoint', 'approve', selectedNode.nodeId)">{{ FLOW_COPY.approve }}</GcButton>
          <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-reject" @click="emit('checkpoint', 'reject', selectedNode.nodeId)">{{ FLOW_COPY.reject }}</GcButton>
        </template>
        <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-stop" @click="emit('checkpoint', 'stop', selectedNode.nodeId)">{{ FLOW_COPY.stop }}</GcButton>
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
