<script setup lang="ts">
import { computed } from 'vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import { flowExecutionGraph } from '@/composables/flowExecutionGraph'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFlowExecutionDetails from '@/components/molecules/GcFlowExecutionDetails.vue'
import GcFlowExecutionRow from '@/components/molecules/GcFlowExecutionRow.vue'
import GcFlowRunHistory from '@/components/molecules/GcFlowRunHistory.vue'
import GcFlowTabFrame from '@/components/organisms/GcFlowTabFrame.vue'
import { FLOW_COPY } from '@/constants/flows'
import { useFlowWorkspaceContext } from '@/composables/useFlowWorkspace'

const { record, runFilter, filteredExecutions, selectedExecution, selectedExecutionId,
  selectedNodeId, checkpointPending, availableExecutions, inspectorOpenByTab,
  recordedRun, busReceipts, busReceiptsPhase, workspaceReceipts, props, emit,
  openExecution, refreshExecutions, canResumeExecution, actOnCheckpoint } = useFlowWorkspaceContext()
const filterOptions = [
  { value: 'all', label: FLOW_COPY.filterAll },
  { value: 'running', label: FLOW_COPY.filterRunning },
  { value: 'completed', label: FLOW_COPY.filterCompleted },
  { value: 'failed', label: FLOW_COPY.filterFailed },
] as const
const visibleSelectedExecution = computed(() => filteredExecutions.value.find(execution => execution.id === selectedExecution.value?.id)
  ?? (availableExecutions.value.length === 0 ? selectedExecution.value : null))
const executionGraph = computed(() => visibleSelectedExecution.value === null
  ? null : flowExecutionGraph(visibleSelectedExecution.value))
const emptyLine = computed(() => availableExecutions.value.length ? FLOW_COPY.noMatchingExecutions : FLOW_COPY.noExecution)
const emptyDetail = computed(() => availableExecutions.value.length ? undefined
  : record.value?.versions.length ? FLOW_COPY.noExecutionDetail : FLOW_COPY.saveVersionFirst)
</script>

<template>
  <GcFlowTabFrame :title="FLOW_COPY.execution" :inspector="availableExecutions.length > 0 || selectedExecution !== null || recordedRun !== null || workspaceReceipts.length > 0 || busReceipts.length > 0">
    <template #toolbar><GcTabs v-model="runFilter" :label="FLOW_COPY.filterStatus" :tabs="filterOptions" /></template>
    <template #actions><GcButton data-ui="flow.refresh-executions" :disabled="!record" @click="record && refreshExecutions(record.summary.id)">{{ FLOW_COPY.refresh }}</GcButton></template>
    <template #main>
      <div v-if="filteredExecutions.length || visibleSelectedExecution" class="flow-run-main">
        <div v-if="filteredExecutions.length" class="flow-run-list" data-ui="flow.executions">
          <GcFlowExecutionRow v-for="execution in filteredExecutions" :key="execution.id" :execution="execution"
            :selected="selectedExecutionId === execution.id" :now="Date.now()" @select="openExecution" />
        </div>
        <div v-if="executionGraph && visibleSelectedExecution" class="flow-run-canvas" data-ui="flow.execution-canvas">
          <div class="flow-run-version">{{ FLOW_COPY.pinnedVersion(visibleSelectedExecution.version) }}</div>
          <GcNodeCanvas :graph="executionGraph" mode="view" :selected-id="selectedNodeId"
            :inspector-open="inspectorOpenByTab.runs" @collapse-inspector="inspectorOpenByTab.runs = false"
            :checkpoint-pending="checkpointPending" @select="selectedNodeId = $event"
            @checkpoint="actOnCheckpoint" />
        </div>
      </div>
      <GcEmptyState v-else layout="stage" icon="agents" :line="emptyLine" :detail="emptyDetail" />
    </template>
    <template #inspector>
      <GcFlowExecutionDetails v-if="visibleSelectedExecution" :execution="visibleSelectedExecution" :selected-node-id="selectedNodeId"
        :checkpoint-pending="checkpointPending" :can-resume="canResumeExecution(visibleSelectedExecution)"
        @select-node="selectedNodeId = $event" @checkpoint="actOnCheckpoint" @open-run="emit('openRun', $event)" />
      <GcFlowRunHistory v-else-if="recordedRun" :detail="recordedRun" :receipts="busReceipts"
        :receipts-phase="busReceiptsPhase" :workspace-receipts="workspaceReceipts"
        :workspace-receipts-phase="props.workspaceReceiptsPhase" @open-workbench="emit('openWorkbench')" />
      <GcEmptyState v-else-if="filteredExecutions.length" icon="agents" :line="FLOW_COPY.selectExecution" />
    </template>
  </GcFlowTabFrame>
</template>

<style scoped>
.flow-run-main { display: flex; flex: 1; flex-direction: column; min-width: 0; min-height: 0; }
.flow-run-list { width: 100%; max-height: 30%; flex: none; overflow: auto; }
.flow-run-canvas { position: relative; display: flex; flex: 1; min-height: 0; }
.flow-run-version { position: absolute; top: var(--gc-size-8); right: var(--gc-size-8); z-index: 2; padding: var(--gc-size-4) var(--gc-size-8); background: var(--gc-elev); }
</style>
