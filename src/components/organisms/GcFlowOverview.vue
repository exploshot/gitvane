<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFlowDetails from '@/components/molecules/GcFlowDetails.vue'
import GcFlowExecutionRow from '@/components/molecules/GcFlowExecutionRow.vue'
import GcFlowTabFrame from '@/components/organisms/GcFlowTabFrame.vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import { FLOW_COPY, FLOW_RECENT_EXECUTION_LIMIT } from '@/constants/flows'
import { useFlowWorkspaceContext } from '@/composables/useFlowWorkspace'

const { record, draft, canvasGraph, availableExecutions, selectedExecutionId,
  runModalOpen, openExecution, tab } = useFlowWorkspaceContext()
const recent = computed(() => [...availableExecutions.value]
  .sort((left, right) => right.createdAtMs - left.createdAtMs)
  .slice(0, FLOW_RECENT_EXECUTION_LIMIT))
</script>

<template>
  <GcFlowTabFrame :title="FLOW_COPY.flowDetails">
    <template #toolbar><span>{{ FLOW_COPY.currentVersion }} {{ record?.summary.latest_version }}</span><span>{{ FLOW_COPY.nodeCount }} {{ draft?.nodes.length }}</span></template>
    <template #actions><GcButton data-ui="flow.open-designer" @click="tab = 'designer'">{{ FLOW_COPY.openInDesigner }}</GcButton></template>
    <template #main><GcNodeCanvas :graph="canvasGraph" mode="view" :selected-id="null" /></template>
    <template #inspector>
      <GcFlowDetails v-if="record && draft" :record="record" :definition="draft" />
      <section class="flow-inspector-section"><h4>{{ FLOW_COPY.recentExecutions }}</h4>
        <div v-if="recent.length" class="flow-inspector-rows">
          <GcFlowExecutionRow v-for="execution in recent" :key="execution.id" :execution="execution" compact
            :selected="selectedExecutionId === execution.id" :now="Date.now()" @select="openExecution" />
        </div>
        <GcEmptyState v-else icon="agents" :line="FLOW_COPY.noExecutionsYet" :detail="FLOW_COPY.noExecutionsDetail">
          <GcButton variant="primary" data-ui="flow.empty-run" @click="runModalOpen = true">{{ FLOW_COPY.runFlow }}</GcButton>
        </GcEmptyState>
      </section>
    </template>
  </GcFlowTabFrame>
</template>

<style scoped>
.flow-inspector-section { display: grid; gap: var(--gc-size-12); margin-top: var(--gc-size-24); padding-top: var(--gc-size-16); border-top: var(--gc-size-1) solid var(--gc-bd); }
.flow-inspector-section h4 { font-weight: 650; }
.flow-inspector-rows { margin-inline: calc(-1 * var(--gc-size-16)); }
</style>
