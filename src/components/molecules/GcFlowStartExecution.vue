<script setup lang="ts">
import { nextTick, onMounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { FLOW_COPY } from '@/constants/flows'

const props = defineProps<{ title: string; brief: string; plan: string; targetBranch: string; unavailable: boolean; open: boolean }>()
const emit = defineEmits<{
  'update:title': [value: string]
  'update:brief': [value: string]
  'update:plan': [value: string]
  'update:targetBranch': [value: string]
  start: []
  cancel: []
}>()
const titleInput = ref<InstanceType<typeof GcTextInput> | null>(null)
const planOpen = ref(false)
onMounted(() => { if (props.open) void nextTick(() => titleInput.value?.focus()) })
watch(() => props.open, open => {
  if (open) void nextTick(() => titleInput.value?.focus())
  else planOpen.value = false
})
</script>

<template>
  <div class="flow-start">
    <GcFormField required :label="FLOW_COPY.packageTitle" :hint="FLOW_COPY.packageTitleHint">
      <GcTextInput ref="titleInput" class="flow-start-field" required :model-value="title" :aria-label="FLOW_COPY.packageTitle" :placeholder="FLOW_COPY.packageTitlePlaceholder" @update:model-value="emit('update:title', $event)" />
    </GcFormField>
    <GcFormField :label="FLOW_COPY.packageBrief" :hint="FLOW_COPY.packageBriefHint">
      <GcTextarea class="flow-start-field" :model-value="brief" :aria-label="FLOW_COPY.packageBrief" :placeholder="FLOW_COPY.packageBriefPlaceholder" rows="3" @update:model-value="emit('update:brief', $event)" />
    </GcFormField>
    <GcFormField required :label="FLOW_COPY.targetBranch">
      <GcTextInput class="flow-start-field" required :model-value="targetBranch" :aria-label="FLOW_COPY.targetBranch" data-ui="flow.target-branch" @update:model-value="emit('update:targetBranch', $event)" />
    </GcFormField>
    <GcButton size="content" variant="ghost" type="button" :aria-expanded="planOpen" data-ui="flow.plan-disclosure" @click="planOpen = !planOpen">{{ FLOW_COPY.addPlan }}</GcButton>
    <GcFormField v-if="planOpen" :label="FLOW_COPY.packagePlan" :hint="FLOW_COPY.packagePlanHint">
      <GcTextarea class="flow-start-field" :model-value="plan" :aria-label="FLOW_COPY.packagePlan" :placeholder="FLOW_COPY.packagePlanPlaceholder" rows="5" @update:model-value="emit('update:plan', $event)" />
    </GcFormField>
    <footer>
      <GcButton type="button" @click="emit('cancel')">{{ FLOW_COPY.cancel }}</GcButton>
      <GcButton variant="primary" data-ui="flow.start-execution" :disabled="unavailable || !title.trim() || !targetBranch.trim()" @click="emit('start')">{{ FLOW_COPY.startExecution }}</GcButton>
    </footer>
  </div>
</template>

<style scoped>
.flow-start { display: grid; gap: var(--gc-size-12); width: min(80vw, calc(var(--gc-size-320) + var(--gc-size-120))); }
.flow-start-field { width: 100%; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-panel); color: var(--gc-tx); }
.flow-start footer { display: flex; justify-content: flex-end; gap: var(--gc-size-8); padding-top: var(--gc-size-8); }
</style>
