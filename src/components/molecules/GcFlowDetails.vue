<script setup lang="ts">
import { computed } from 'vue'
import GcDefinitionList from '@/components/atoms/GcDefinitionList.vue'
import { FLOW_COPY } from '@/constants/flows'
import type { FlowDefinition, FlowRecord } from '@/types/generated/bindings'
import type { DefinitionEntry } from '@/constants/definitionList'

const props = defineProps<{ record: FlowRecord; definition: FlowDefinition }>()
const entries = computed<DefinitionEntry[]>(() => [
  { id: 'version', label: FLOW_COPY.currentVersion, value: String(props.record.summary.latest_version) },
  { id: 'nodes', label: FLOW_COPY.nodeCount, value: String(props.definition.nodes.length) },
  { id: 'entry', label: FLOW_COPY.entryNode, value: props.definition.nodes.find(node => node.type === 'package.received')?.label ?? FLOW_COPY.unavailableValue },
  { id: 'parallel', label: FLOW_COPY.maxParallelAgents, value: String(props.definition.limits.max_parallel_agents) },
  { id: 'steps', label: FLOW_COPY.maxSteps, value: String(props.definition.limits.max_steps) },
  { id: 'saved', label: FLOW_COPY.lastSaved, value: FLOW_COPY.unavailableValue },
])
</script>

<template>
  <GcDefinitionList section-id="flow-details" :entries="entries" />
</template>
