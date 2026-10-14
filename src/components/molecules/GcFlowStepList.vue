<script setup lang="ts">
import GcListRow from '@/components/molecules/GcListRow.vue'
import { computed } from 'vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { FLOW_COPY, FLOW_FAILURE_STATES } from '@/constants/flows'
import type { FlowDefinition, FlowSimulation } from '@/types/generated/bindings'

const props = defineProps<{ events: FlowSimulation['events']; nodes: FlowDefinition['nodes']; currentStep: number }>()
const emit = defineEmits<{ select: [index: number] }>()
const steps = computed(() => props.events.map((event, index) => {
  const node = props.nodes.find(item => item.id === event.node_id)
  if (!node) throw new Error(FLOW_COPY.missingSimulationNode)
  return {
    number: index + 1,
    label: node.label,
    outcome: event.outcome ?? FLOW_COPY.doneNode,
    tone: FLOW_FAILURE_STATES.has(event.outcome ?? '') ? 'danger' : 'success',
  } as const
}))
</script>

<template>
  <ol class="flow-step-list" data-ui="flow.simulation-steps">
    <li v-for="(step, index) in steps" :key="index">
      <GcListRow :full-title="step.label" :selected="currentStep === index" :aria-current="currentStep === index ? 'step' : undefined"
        :aria-label="`${FLOW_COPY.step} ${step.number}: ${step.label}`"
        :data-ui="currentStep === index ? 'flow.simulation-step' : undefined" @click="emit('select', index)">
        <template #leading><span class="flow-step-number" aria-hidden="true">{{ step.number }}</span></template>
        <template #title>{{ step.label }}</template>
        <template #meta><GcStatusPill :tone="step.tone" :label="step.outcome" /></template>
      </GcListRow>
    </li>
  </ol>
</template>

<style scoped>
.flow-step-list { margin-inline: calc(-1 * var(--gc-size-16)); }
.flow-step-number { display: grid; place-items: center; width: var(--gc-size-24); height: var(--gc-size-24); border-radius: var(--gc-size-4); background: var(--gc-elev2); color: var(--gc-tx3); font-size: var(--gc-size-11_5); }
</style>
