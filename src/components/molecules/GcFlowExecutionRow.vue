<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { computed } from 'vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import { FLOW_COPY, FLOW_DAY_MS, FLOW_HOUR_MS, FLOW_MINUTE_MS } from '@/constants/flows'
import { FLOW_FAILURE_STATES } from '@/constants/flows'
import type { StatusTone } from '@/constants/shell'
import type { FlowExecution } from '@/types/generated/bindings'

const props = defineProps<{ execution: FlowExecution; selected: boolean; now: number; compact?: boolean }>()
const emit = defineEmits<{ select: [id: string] }>()
const elapsed = computed(() => Math.max(0, props.now - props.execution.createdAtMs))
const relativeTime = computed(() => elapsed.value >= FLOW_DAY_MS ? FLOW_COPY.timeDays(Math.floor(elapsed.value / FLOW_DAY_MS))
  : elapsed.value >= FLOW_HOUR_MS ? FLOW_COPY.timeHours(Math.floor(elapsed.value / FLOW_HOUR_MS))
    : elapsed.value >= FLOW_MINUTE_MS ? FLOW_COPY.timeMinutes(Math.floor(elapsed.value / FLOW_MINUTE_MS)) : FLOW_COPY.timeJustNow)
const durationMillis = computed(() => Math.max(0, (props.execution.state === 'completed' || props.execution.state === 'stopped' || FLOW_FAILURE_STATES.has(props.execution.state)
  ? props.execution.updatedAtMs : props.now) - props.execution.createdAtMs))
const duration = computed(() => durationMillis.value >= FLOW_MINUTE_MS
  ? FLOW_COPY.durationMinutes(Math.floor(durationMillis.value / FLOW_MINUTE_MS))
  : FLOW_COPY.durationSeconds(Math.floor(durationMillis.value / MILLISECONDS_PER_SECOND)))
const nodeLabel = computed(() => props.execution.definition.nodes.find(node => node.id === props.execution.currentNodeId)?.label ?? props.execution.currentNodeId)
const tone = computed<StatusTone>(() => FLOW_FAILURE_STATES.has(props.execution.state) ? 'danger'
  : props.execution.state === 'completed' ? 'success' : props.execution.state === 'stopped' ? 'neutral' : 'warning')
</script>

<template>
  <GcListRow :full-title="execution.package.title" :density="compact ? 'compact' : 'comfortable'" :selected="selected" :data-execution="execution.id" @click="emit('select', execution.id)">
    <template #leading><GcStatusPill :tone="tone" :label="FLOW_COPY.executionStates[execution.state]" /></template>
    <template #title><span class="font-semibold">{{ execution.package.title }}</span></template>
    <template v-if="!compact" #subtitle>{{ nodeLabel }}</template>
    <template #meta><time :datetime="new Date(execution.createdAtMs).toISOString()">{{ relativeTime }}</time><span v-if="!compact">{{ duration }}</span></template>
  </GcListRow>
</template>
