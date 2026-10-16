<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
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
  openExecution, tab, inspectorOpenByTab } = useFlowWorkspaceContext()
const recent = computed(() => [...availableExecutions.value]
  .sort((left, right) => right.createdAtMs - left.createdAtMs)
  .slice(0, FLOW_RECENT_EXECUTION_LIMIT))
</script>

<template>
  <GcFlowTabFrame :title="FLOW_COPY.flowDetails">
    <template #actions><GcButton data-ui="flow.open-designer" @click="tab = 'designer'">{{ FLOW_COPY.openInDesigner }}</GcButton></template>
    <template #main><GcNodeCanvas :graph="canvasGraph" mode="view" :selected-id="null"
      :inspector-open="inspectorOpenByTab.overview" @collapse-inspector="inspectorOpenByTab.overview = false" /></template>
    <template #inspector>
      <GcFlowDetails v-if="record && draft" :record="record" :definition="draft" />
      <section class="flow-inspector-section"><GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.recentExecutions" />
        <div v-if="recent.length" class="flow-inspector-rows">
          <GcFlowExecutionRow v-for="execution in recent" :key="execution.id" :execution="execution" compact
            :selected="selectedExecutionId === execution.id" :now="Date.now()" @select="openExecution" />
        </div>
        <GcEmptyState v-else layout="stage" icon="agents" :line="FLOW_COPY.noExecutionsYet"
          :detail="record?.versions.length ? FLOW_COPY.noExecutionsDetail : FLOW_COPY.saveVersionFirst" />
        <GcButton data-ui="flow.all-runs" @click="tab = 'runs'">{{ FLOW_COPY.allRuns }}</GcButton>
      </section>
    </template>
  </GcFlowTabFrame>
</template>

<style scoped>
.flow-inspector-section { display: grid; gap: var(--gc-size-12); margin-top: var(--gc-size-24); padding-top: var(--gc-size-16); border-top: var(--gc-size-1) solid var(--gc-bd); }
.flow-inspector-rows { margin-inline: calc(-1 * var(--gc-size-16)); }
</style>
