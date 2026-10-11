<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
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
    <li v-for="(step, index) in steps" :key="index" :class="{ current: currentStep === index }">
      <GcButton unstyled type="button" class="flow-step-row" :aria-current="currentStep === index ? 'step' : undefined"
        :aria-label="`${FLOW_COPY.step} ${step.number}: ${step.label}`"
        :data-ui="currentStep === index ? 'flow.simulation-step' : undefined" @click="emit('select', index)">
        <span class="flow-step-number" aria-hidden="true">{{ step.number }}</span>
        <span class="flow-step-label">{{ step.label }}</span>
        <GcStatusPill :tone="step.tone" :label="step.outcome" />
      </GcButton>
    </li>
  </ol>
</template>

<style scoped>
.flow-step-list { margin-inline: calc(-1 * var(--gc-size-16)); }
.flow-step-list li { border-left: var(--gc-size-2) solid transparent; border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flow-step-list li.current { border-left-color: var(--gc-ac); background: var(--gc-acbg); }
.flow-step-row { display: grid; grid-template-columns: var(--gc-size-24) minmax(0, 1fr) auto; align-items: center; gap: var(--gc-size-8); width: 100%; min-height: var(--gc-size-48); padding: var(--gc-size-8) var(--gc-size-16); text-align: left; color: var(--gc-tx); }
.flow-step-row:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
.flow-step-number { display: grid; place-items: center; width: var(--gc-size-24); height: var(--gc-size-24); border-radius: var(--gc-size-4); background: var(--gc-elev2); color: var(--gc-tx3); font-size: var(--gc-size-11_5); }
.flow-step-label { min-width: 0; overflow-wrap: anywhere; }
</style>
