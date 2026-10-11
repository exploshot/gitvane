<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { FLOW_COPY } from '@/constants/flows'
import type { FlowSimulation } from '@/types/generated/bindings'

defineProps<{ events: FlowSimulation['events']; currentStep: number }>()
const emit = defineEmits<{ select: [index: number] }>()
</script>

<template>
  <ol class="flow-step-list" data-ui="flow.simulation-steps">
    <li v-for="(event, index) in events" :key="index" :class="{ current: currentStep === index }">
      <GcButton size="content" variant="ghost" :aria-current="currentStep === index ? 'step' : undefined"
        :data-ui="currentStep === index ? 'flow.simulation-step' : undefined" @click="emit('select', index)">
        {{ FLOW_COPY.step }} {{ index + 1 }} · {{ event.node_id }} · {{ event.outcome ?? FLOW_COPY.doneNode }}
      </GcButton>
    </li>
  </ol>
</template>

<style scoped>
.flow-step-list { display: grid; gap: var(--gc-size-4); }
.flow-step-list li.current { background: var(--gc-acbg); }
.flow-step-list button { width: 100%; padding: var(--gc-size-8); text-align: left; }
</style>
