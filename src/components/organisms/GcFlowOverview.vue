<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFlowDetails from '@/components/molecules/GcFlowDetails.vue'
import GcFlowExecutionRow from '@/components/molecules/GcFlowExecutionRow.vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import { routeFlow } from '@/composables/flowLayout'
import { FLOW_CANVAS, FLOW_COPY, FLOW_RECENT_EXECUTION_LIMIT } from '@/constants/flows'
import type { FlowDefinition, FlowExecution, FlowRecord } from '@/types/generated/bindings'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

const props = defineProps<{
  graph: NodeCanvasGraph
  record: FlowRecord
  definition: FlowDefinition
  executions: FlowExecution[]
  selectedExecutionId: string | null
  unavailableMessage: string | null
  canRun: boolean
  now: number
}>()
const emit = defineEmits<{ run: []; selectExecution: [id: string] }>()
const recent = computed(() => [...props.executions]
  .sort((left, right) => right.createdAtMs - left.createdAtMs)
  .slice(0, FLOW_RECENT_EXECUTION_LIMIT))
const canvasHeight = computed(() => Math.min(FLOW_CANVAS.overviewHeightMax,
  Math.max(FLOW_CANVAS.overviewHeightMin, routeFlow(props.graph).height)))
</script>

<template>
  <div class="flows-page flows-overview">
    <GcCard class="flows-graph-card">
      <div class="flows-overview-canvas" :style="{ height: `${canvasHeight}px` }">
        <GcNodeCanvas :graph="graph" mode="view" :selected-id="null" />
      </div>
    </GcCard>
    <div class="flows-overview-grid">
      <GcCard class="flows-summary-card">
        <h3>{{ FLOW_COPY.recentExecutions }}</h3>
        <div v-if="recent.length" class="flows-recent-list">
          <GcFlowExecutionRow v-for="execution in recent" :key="execution.id" :execution="execution"
            :selected="selectedExecutionId === execution.id" :now="now" @select="emit('selectExecution', $event)" />
        </div>
        <GcEmptyState v-else-if="unavailableMessage" icon="agents" :line="unavailableMessage" />
        <GcEmptyState v-else icon="agents" :line="FLOW_COPY.noExecutionsYet" :detail="FLOW_COPY.noExecutionsDetail">
          <GcButton v-if="canRun" variant="primary" data-ui="flow.empty-run" @click="emit('run')">{{ FLOW_COPY.runFlow }}</GcButton>
        </GcEmptyState>
      </GcCard>
      <GcCard class="flows-summary-card">
        <h3>{{ FLOW_COPY.flowDetails }}</h3>
        <GcFlowDetails :record="record" :definition="definition" />
      </GcCard>
    </div>
  </div>
</template>

<style scoped>
.flows-overview { display: grid; flex: 1; min-height: 0; align-content: start; gap: var(--gc-size-16); overflow: auto; padding: var(--gc-size-16); }
.flows-graph-card { min-width: 0; overflow: auto; }
.flows-overview-canvas { display: flex; min-height: var(--gc-size-300); width: 100%; overflow: hidden; }
.flows-overview-grid { display: grid; grid-template-columns: minmax(0, 2fr) minmax(var(--gc-size-260), 1fr); gap: var(--gc-size-16); align-items: stretch; }
.flows-summary-card { display: grid; align-content: start; gap: var(--gc-size-12); min-width: 0; padding: var(--gc-size-16); }
.flows-summary-card h3 { font-weight: 650; padding-bottom: var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-recent-list { margin-inline: calc(-1 * var(--gc-size-16)); }
@media (max-width: 900px) { .flows-overview-grid { grid-template-columns: 1fr; } }
</style>
