<script setup lang="ts" generic="T extends string | number">
import { inject } from 'vue'
import type { Ref } from 'vue'
import { FORM_FIELD_HINT_ID } from '@/constants/formField'
const hintId = inject<Ref<string | undefined> | undefined>(FORM_FIELD_HINT_ID, undefined)
const props = withDefaults(defineProps<{ modelValue?: T | number | null; value?: T | number | null; size?: 'default' | 'compact'; variant?: 'default' | 'settings'; surface?: 'raised' | 'sunken'; label?: string; disabled?: boolean; options?: readonly { value: T; label: string; disabled?: boolean }[] }>(), { size: 'default', variant: 'default' })
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
</script>

<template>
  <select :value="props.modelValue ?? props.value" :aria-label="label" :aria-describedby="hintId" :disabled="disabled" :class="{ 'gc-select-compact': size === 'compact', 'gc-select-settings': variant === 'settings', 'gc-select-surface': surface, 'gc-select-sunken': surface === 'sunken' }" @change="emit('update:modelValue', ($event.target as HTMLSelectElement).value as T)">
    <option v-for="option in options" :key="option.value" :value="option.value" :disabled="option.disabled">{{ option.label }}</option>
    <slot />
  </select>
</template>

<style scoped>
.gc-select-compact { min-height: var(--gc-size-28); padding: var(--gc-size-4) var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); color: var(--gc-tx); font-size: var(--gc-size-12); }
.gc-select-compact:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.gc-select-settings { min-width: 0; height: var(--gc-size-30); padding: 0 var(--gc-size-11); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); color: var(--gc-tx); font-size: var(--gc-size-12_5); }
.gc-select-settings:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.gc-select-settings:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
.gc-select-surface { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); }
.gc-select-sunken { background: var(--gc-bg); }
</style>
