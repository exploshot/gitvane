<script setup lang="ts">
import { ref } from 'vue'
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const props = withDefaults(defineProps<{ modelValue?: string | number; value?: string | number; modelModifiers?: { trim?: boolean; number?: boolean }; label?: string; variant?: 'default' | 'settings'; mono?: boolean; invalid?: boolean }>(), { variant: 'default' })
const element = ref<HTMLInputElement | null>(null)
defineExpose({ focus: () => element.value?.focus() })
</script>

<template>
  <input ref="element" :value="props.modelValue ?? props.value" :aria-label="label" :aria-invalid="invalid || undefined" :class="{ 'gc-text-input-settings': variant === 'settings', 'gc-text-input-mono': mono }" @input="emit('update:modelValue', ($event.target as HTMLInputElement).value)">
</template>

<style scoped>
.gc-text-input-settings { min-width: 0; height: var(--gc-size-30); padding: 0 var(--gc-size-11); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-bg); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.gc-text-input-settings:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.gc-text-input-settings:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
.gc-text-input-mono { font-family: var(--gc-font-mono); }
</style>
