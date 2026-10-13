<script setup lang="ts">
import { inject, ref } from 'vue'
import type { Ref } from 'vue'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)
const emit = defineEmits<{ 'update:modelValue': [value: string]; 'update:checked': [value: boolean] }>()
const props = withDefaults(defineProps<{ modelValue?: string | number; value?: string | number; checked?: boolean; modelModifiers?: { trim?: boolean; number?: boolean }; label?: string; variant?: 'default' | 'settings'; surface?: 'raised' | 'sunken'; mono?: boolean; invalid?: boolean; disabled?: boolean }>(), { variant: 'default' })
const element = ref<HTMLInputElement | null>(null)
defineExpose({ focus: () => element.value?.focus(), getElement: () => element.value })
</script>

<template>
  <input ref="element" :value="props.modelValue ?? props.value" :checked="props.checked" :disabled="disabled" :aria-label="label" :aria-describedby="hintId" :aria-invalid="invalid || undefined" :class="{ 'gc-text-input-settings': variant === 'settings', 'gc-text-input-mono': mono, 'gc-text-input-surface': surface, 'gc-text-input-sunken': surface === 'sunken' }"
    @input="emit('update:modelValue', ($event.target as HTMLInputElement).value)"
    @change="emit('update:checked', ($event.target as HTMLInputElement).checked)">
</template>

<style scoped>
.gc-text-input-settings { min-width: 0; height: var(--gc-size-30); padding: 0 var(--gc-size-11); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-bg); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.gc-text-input-settings:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.gc-text-input-settings:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
.gc-text-input-mono { font-family: var(--gc-font-mono); }
.gc-text-input-surface { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); }
.gc-text-input-sunken { background: var(--gc-bg); }
</style>
