<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { FLOW_COPY, visibleFlowState } from '@/constants/flows'
import type { AgentRunDetail, BusConversationEntry, BusConversationReceipt } from '@/types/generated/bindings'

defineProps<{
  detail: AgentRunDetail
  receipts: BusConversationReceipt[]
  receiptsPhase: 'idle' | 'loading' | 'ready' | 'unavailable'
  workspaceReceipts: BusConversationEntry[]
  workspaceReceiptsPhase?: 'idle' | 'loading' | 'ready' | 'unavailable' | 'error'
}>()
const emit = defineEmits<{ openWorkbench: [] }>()
</script>

<template>
  <section class="flow-run-history" data-ui="flow.selected-run">
    <GcSectionHeader variant="panel" as="h4" :title="FLOW_COPY.selectedRunTitle(detail.run.runId)" />
    <GcButton size="row" data-ui="agent-workspace.flows.open-workbench" @click="emit('openWorkbench')">{{ FLOW_COPY.openWorkbench }}</GcButton>
    <p>{{ FLOW_COPY.runUnlinked }}</p>
    <p>{{ FLOW_COPY.runState }} · {{ visibleFlowState(detail.run.state) }}</p>
    <GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.executionPath" />
    <GcEmptyState v-if="detail.steps.length === 0" icon="agents" :line="FLOW_COPY.noRecordedSteps" />
    <ol v-else data-ui="flow.run-steps"><li v-for="step in detail.steps" :key="step.sequence">
      {{ step.sequence }} · {{ step.kind }} · {{ visibleFlowState(step.state) }} · {{ FLOW_COPY.attempt }} {{ step.attempt }}
    </li></ol>
    <GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.receipts" />
    <GcEmptyState v-if="receiptsPhase === 'ready' && receipts.length === 0" icon="agents" :line="FLOW_COPY.noReceipts" />
    <ul v-else-if="receiptsPhase === 'ready'" data-ui="flow.run-receipts"><li v-for="receipt in receipts" :key="receipt.id">
      {{ receipt.recipient }} · {{ FLOW_COPY.receiptStates[receipt.state] }}
    </li></ul>
    <GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.artifacts" />
    <GcEmptyState v-if="detail.artifacts.length === 0" icon="file" :line="FLOW_COPY.noArtifacts" />
    <ul v-else data-ui="flow.run-artifacts"><li v-for="artifact in detail.artifacts" :key="artifact.id">
      {{ artifact.kind }} · {{ artifact.id }} · {{ artifact.sizeBytes }} {{ FLOW_COPY.bytes }}
    </li></ul>
    <GcSectionHeader variant="eyebrow" as="h4" :title="FLOW_COPY.workspaceReceipts" />
    <p>{{ FLOW_COPY.workspaceReceiptsScope }}</p>
    <p v-if="workspaceReceiptsPhase === 'loading'">{{ FLOW_COPY.workspaceReceiptsLoading }}</p>
    <GcEmptyState v-else-if="workspaceReceipts.length === 0" icon="messageSquare" :line="FLOW_COPY.noWorkspaceReceipts" />
    <ul v-else data-ui="agent-workspace.flows.receipts"><li v-for="entry in workspaceReceipts" :key="entry.message.id">
      {{ entry.message.threadId }} · {{ entry.message.kind }}
      <span v-if="entry.delivery"> · {{ entry.delivery.recipient }} · {{ FLOW_COPY.receiptStates[entry.delivery.state] }}</span>
      <span v-for="receipt in entry.receipts" :key="receipt.id"> · {{ receipt.recipient }} · {{ FLOW_COPY.receiptStates[receipt.state] }}</span>
    </li></ul>
  </section>
</template>

<style scoped>
.flow-run-history { display: grid; justify-items: start; gap: var(--gc-size-12); overflow-wrap: anywhere; }
li { margin: var(--gc-size-4) 0; font-size: var(--gc-size-12); }
</style>
