<script setup lang="ts">
import { inject, ref } from 'vue'
import type { Ref } from 'vue'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)

defineProps<{ modelValue?: string; value?: string | null; disabled?: boolean; readonly?: boolean; surface?: 'raised' | 'sunken' }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const element = ref<HTMLTextAreaElement | null>(null)
defineExpose({ focus: () => element.value?.focus(), element, getElement: () => element.value })
</script>

<template>
  <textarea ref="element" :value="modelValue ?? value" :aria-describedby="hintId" :disabled="disabled" :readonly="readonly" :class="{ 'gc-textarea-surface': surface, 'gc-textarea-sunken': surface === 'sunken' }" @input="emit('update:modelValue', ($event.target as HTMLTextAreaElement).value)" />
</template>

<style scoped>
.gc-textarea-surface { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); }
.gc-textarea-sunken { background: var(--gc-bg); }
</style>
