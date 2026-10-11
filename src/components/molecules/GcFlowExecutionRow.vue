<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { FLOW_COPY, FLOW_DAY_MS, FLOW_HOUR_MS, FLOW_MINUTE_MS, FLOW_MILLIS_PER_SECOND } from '@/constants/flows'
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
  : FLOW_COPY.durationSeconds(Math.floor(durationMillis.value / FLOW_MILLIS_PER_SECOND)))
const nodeLabel = computed(() => props.execution.definition.nodes.find(node => node.id === props.execution.currentNodeId)?.label ?? props.execution.currentNodeId)
const tone = computed<StatusTone>(() => FLOW_FAILURE_STATES.has(props.execution.state) ? 'failed'
  : props.execution.state === 'completed' ? 'passed' : props.execution.state === 'stopped' ? 'neutral' : 'running')
</script>

<template>
  <GcButton class="flow-execution-row" :class="{ compact }" size="content" variant="ghost" type="button" :data-execution="execution.id" :aria-current="selected ? 'true' : undefined" @click="emit('select', execution.id)">
    <GcStatusPill :tone="tone" :label="FLOW_COPY.executionStates[execution.state]" />
    <span class="flow-execution-title">{{ execution.package.title }}</span>
    <span class="flow-execution-node">{{ nodeLabel }}</span>
    <time :datetime="new Date(execution.createdAtMs).toISOString()">{{ relativeTime }}</time>
    <span>{{ duration }}</span>
  </GcButton>
</template>

<style scoped>
.flow-execution-row { display: grid; grid-template-columns: auto minmax(0, 2fr) minmax(0, 1fr) auto auto; align-items: center; gap: var(--gc-size-12); width: 100%; padding: var(--gc-size-12); text-align: left; border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flow-execution-row[aria-current="true"] { background: var(--gc-acbg); }
.flow-execution-title { min-width: 0; font-weight: 600; overflow-wrap: anywhere; }
.flow-execution-row.compact { grid-template-columns: minmax(0, 1fr) auto; gap: var(--gc-size-4); padding: var(--gc-size-8) var(--gc-size-16); }
.flow-execution-row.compact .flow-execution-title { grid-column: 1; grid-row: 1; }
.flow-execution-row.compact time { grid-column: 2; grid-row: 1; }
.flow-execution-row.compact > :first-child { grid-column: 1; grid-row: 2; justify-self: start; }
.flow-execution-row.compact .flow-execution-node, .flow-execution-row.compact > span:last-child { display: none; }
.flow-execution-node, time, .flow-execution-row > span:last-child { color: var(--gc-tx3); font-size: var(--gc-size-11_5); }
@media (max-width: 900px) { .flow-execution-row { grid-template-columns: auto 1fr auto; } .flow-execution-node, .flow-execution-row > span:last-child { display: none; } }
</style>
