<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFlowExecutionDetails from '@/components/molecules/GcFlowExecutionDetails.vue'
import GcFlowExecutionRow from '@/components/molecules/GcFlowExecutionRow.vue'
import GcFlowRunHistory from '@/components/molecules/GcFlowRunHistory.vue'
import GcFlowTabFrame from '@/components/organisms/GcFlowTabFrame.vue'
import { FLOW_COPY } from '@/constants/flows'
import { useFlowWorkspaceContext } from '@/composables/useFlowWorkspace'

const { record, runFilter, filteredExecutions, selectedExecution, selectedExecutionId,
  selectedNodeId, checkpointPending, runModalOpen, runUnavailable,
  recordedRun, busReceipts, busReceiptsPhase, workspaceReceipts, props, emit,
  openExecution, refreshExecutions, canResumeExecution, actOnCheckpoint } = useFlowWorkspaceContext()
const filterOptions = [
  { value: 'all', label: FLOW_COPY.filterAll },
  { value: 'running', label: FLOW_COPY.filterRunning },
  { value: 'completed', label: FLOW_COPY.filterCompleted },
  { value: 'failed', label: FLOW_COPY.filterFailed },
] as const
</script>

<template>
  <GcFlowTabFrame :title="FLOW_COPY.execution">
    <template #toolbar><GcSegmentedControl v-model="runFilter" :label="FLOW_COPY.filterStatus" :options="filterOptions" /></template>
    <template #actions><GcButton data-ui="flow.refresh-executions" :disabled="!record" @click="record && refreshExecutions(record.summary.id)">{{ FLOW_COPY.refresh }}</GcButton></template>
    <template #main>
      <div v-if="filteredExecutions.length" class="flow-run-list" data-ui="flow.executions">
        <GcFlowExecutionRow v-for="execution in filteredExecutions" :key="execution.id" :execution="execution"
          :selected="selectedExecutionId === execution.id" :now="Date.now()" @select="openExecution" />
      </div>
      <div v-else class="flow-run-empty"><GcEmptyState icon="agents" :line="FLOW_COPY.noExecution">
        <GcButton v-if="!runUnavailable" variant="primary" data-ui="flow.empty-run" @click="runModalOpen = true">{{ FLOW_COPY.runFlow }}</GcButton>
      </GcEmptyState></div>
    </template>
    <template #inspector>
      <GcFlowExecutionDetails v-if="selectedExecution" :execution="selectedExecution" :selected-node-id="selectedNodeId"
        :checkpoint-pending="checkpointPending" :can-resume="canResumeExecution(selectedExecution)"
        @select-node="selectedNodeId = $event" @checkpoint="actOnCheckpoint" @open-run="emit('openRun', $event)" />
      <GcFlowRunHistory v-else-if="recordedRun" :detail="recordedRun" :receipts="busReceipts"
        :receipts-phase="busReceiptsPhase" :workspace-receipts="workspaceReceipts"
        :workspace-receipts-phase="props.workspaceReceiptsPhase" @open-workbench="emit('openWorkbench')" />
      <GcEmptyState v-else icon="agents" :line="FLOW_COPY.selectExecution" />
    </template>
  </GcFlowTabFrame>
</template>

<style scoped>
.flow-run-list { width: 100%; overflow: auto; }
.flow-run-empty { display: grid; flex: 1; place-items: center; }
</style>
