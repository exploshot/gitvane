<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcFlowStepList from '@/components/molecules/GcFlowStepList.vue'
import GcFlowTabFrame from '@/components/organisms/GcFlowTabFrame.vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import { FLOW_COPY } from '@/constants/flows'
import { useFlowWorkspaceContext } from '@/composables/useFlowWorkspace'

const { branchingNodes, choices, nodeType, canSaveVersion, pending, runSimulation,
  canvasGraph, currentEvent, simulation, simulationEvents, simulationStep } = useFlowWorkspaceContext()
</script>

<template>
  <GcFlowTabFrame :title="FLOW_COPY.stepTrace">
    <template #toolbar>
      <GcFormField v-for="node in branchingNodes" :key="node.id" class="flow-outcome-field" :label="node.label">
        <GcSelect v-model="choices[node.id]" :aria-label="node.label">
          <option disabled value="">{{ FLOW_COPY.chooseOutcome }}</option>
          <option v-for="outcome in nodeType(node.type)?.outcomes ?? []" :key="outcome" :value="outcome">{{ outcome }}</option>
        </GcSelect>
      </GcFormField>
    </template>
    <template #actions><GcButton :disabled="!canSaveVersion || pending" data-ui="flow.simulate" @click="runSimulation">{{ FLOW_COPY.simulationRun }}</GcButton></template>
    <template #main><GcNodeCanvas :graph="canvasGraph" mode="view" :selected-id="currentEvent?.node_id ?? null" /></template>
    <template #inspector-actions>
      <GcIconButton icon="chevronLeft" :label="FLOW_COPY.previous" :disabled="!simulation || simulationStep === 0" data-ui="flow.previous-step" @click="simulationStep -= 1" />
      <GcIconButton icon="chevronRight" :label="FLOW_COPY.next" :disabled="!simulation || simulationStep >= simulationEvents.length - 1" data-ui="flow.next-step" @click="simulationStep += 1" />
    </template>
    <template #inspector>
      <GcFlowStepList v-if="simulation" :events="simulationEvents" :nodes="simulation.definition.nodes" :current-step="simulationStep" @select="simulationStep = $event" />
      <GcEmptyState v-else icon="agents" :line="FLOW_COPY.simulationEmpty" />
    </template>
  </GcFlowTabFrame>
</template>

<style scoped>
.flow-outcome-field { display: flex; align-items: center; gap: var(--gc-size-8); font-size: var(--gc-size-12); }
.flow-outcome-field :deep(select) { padding: var(--gc-size-4); border: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); color: var(--gc-tx); }
</style>
