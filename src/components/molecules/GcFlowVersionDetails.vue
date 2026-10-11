<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcDefinitionList from '@/components/atoms/GcDefinitionList.vue'
import { FLOW_COPY } from '@/constants/flows'
import type { FlowRecord } from '@/types/generated/bindings'

const props = defineProps<{ version: FlowRecord['versions'][number]; yaml: string | null }>()
const emit = defineEmits<{ copy: [number: number]; viewYaml: [number: number] }>()
const entries = computed(() => [
  { id: 'version', label: FLOW_COPY.version, value: String(props.version.number) },
  { id: 'nodes', label: FLOW_COPY.nodeCount, value: String(props.version.definition.nodes.length) },
  { id: 'connections', label: FLOW_COPY.connections, value: String(props.version.definition.edges.length) },
  { id: 'parallel', label: FLOW_COPY.maxParallelAgents, value: String(props.version.definition.limits.max_parallel_agents) },
  { id: 'steps', label: FLOW_COPY.maxSteps, value: String(props.version.definition.limits.max_steps) },
])
</script>

<template>
  <div class="flow-version-details">
    <GcDefinitionList section-id="flow-version" :entries="entries" />
    <div class="flow-version-actions">
      <GcButton @click="emit('copy', version.number)">{{ FLOW_COPY.copyToDraft }}</GcButton>
      <GcButton @click="emit('viewYaml', version.number)">{{ FLOW_COPY.viewYaml }}</GcButton>
    </div>
    <pre v-if="yaml" data-ui="flow.version-yaml">{{ yaml }}</pre>
  </div>
</template>

<style scoped>
.flow-version-details { display: grid; gap: var(--gc-size-16); }
.flow-version-actions { display: flex; flex-wrap: wrap; gap: var(--gc-size-8); }
pre { min-width: 0; overflow: auto; white-space: pre-wrap; }
</style>
