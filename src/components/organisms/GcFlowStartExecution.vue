<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { FLOW_COPY } from '@/constants/flows'

const props = defineProps<{ title: string; brief: string; plan: string; unavailable: boolean }>()
const emit = defineEmits<{
  'update:title': [value: string]
  'update:brief': [value: string]
  'update:plan': [value: string]
  start: []
}>()
</script>

<template>
  <section class="flows-card flows-start">
    <h3>{{ FLOW_COPY.startExecution }}</h3>
    <div class="flows-form-grid">
      <GcFormField :label="FLOW_COPY.packageTitle"><GcTextInput :model-value="title" :aria-label="FLOW_COPY.packageTitle" :placeholder="FLOW_COPY.packageTitlePlaceholder" @update:model-value="emit('update:title', $event)" /></GcFormField>
      <GcFormField :label="FLOW_COPY.packageBrief"><GcTextarea :model-value="brief" :aria-label="FLOW_COPY.packageBrief" :placeholder="FLOW_COPY.packageBriefPlaceholder" @update:model-value="emit('update:brief', $event)" /></GcFormField>
      <GcFormField class="flows-form-wide" :label="FLOW_COPY.packagePlan"><GcTextarea :model-value="plan" :aria-label="FLOW_COPY.packagePlan" :placeholder="FLOW_COPY.packagePlanPlaceholder" @update:model-value="emit('update:plan', $event)" /></GcFormField>
    </div>
    <GcButton variant="primary" data-ui="flow.start-execution" :disabled="unavailable || !props.title.trim() || !props.brief.trim()" @click="emit('start')">{{ FLOW_COPY.startExecution }}</GcButton>
  </section>
</template>

<style scoped>
.flows-card { min-width: 0; padding: var(--gc-size-16); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); }
.flows-start { display: grid; gap: var(--gc-size-12); align-content: start; }
.flows-start h3 { margin-block: var(--gc-size-16) var(--gc-size-8); font-weight: 650; }
.flows-form-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--gc-size-12); }
.flows-form-wide { grid-column: 1 / -1; }
.flows-start input, .flows-start textarea { width: 100%; min-width: 0; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-panel); color: var(--gc-tx); }
.flows-start input { height: var(--gc-size-34); }
.flows-start .flows-form-grid > :nth-child(2) textarea { height: var(--gc-size-34); min-height: var(--gc-size-34); resize: vertical; }
.flows-start textarea { min-height: var(--gc-size-96); }
.flows-start button { justify-self: start; }
@media (max-width: 900px) { .flows-form-grid { grid-template-columns: 1fr; } }
</style>
