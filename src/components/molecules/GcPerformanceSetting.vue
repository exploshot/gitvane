<script setup lang="ts">
import { ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import { PERFORMANCE_COPY, PERFORMANCE_FIELDS } from '@/constants/performance'
import type { PerformanceKey } from '@/constants/performance'

const props = defineProps<{ field: typeof PERFORMANCE_FIELDS[number]; value: number; disabled?: boolean }>()
const emit = defineEmits<{ change: [key: PerformanceKey, value: number]; reset: [key: PerformanceKey] }>()
const draft = ref(String(props.value))
watch(() => props.value, value => { draft.value = String(value) })

function save(): void {
  const value = Number(draft.value)
  emit('change', props.field.key, value)
}
</script>

<template>
  <GcSettingsRow :label="field.label" :description="`${field.hint} ${PERFORMANCE_COPY.bounds(field.min, field.max)}. ${PERFORMANCE_COPY.defaultValue(field.defaultValue)}`">
    <div class="flex items-center gap-gc-4">
      <GcTextInput type="number" :min="field.min" :max="field.max" :step="field.step" :model-value="draft" :disabled="disabled"
        :aria-label="field.label" @update:model-value="draft = $event" @change="save" />
      <GcButton :disabled="disabled || value === field.defaultValue" @click="emit('reset', field.key)">{{ PERFORMANCE_COPY.reset }}</GcButton>
    </div>
  </GcSettingsRow>
</template>
