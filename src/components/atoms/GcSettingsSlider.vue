<script setup lang="ts">
import { computed } from 'vue'
import { SETTINGS_CONTROL_PERCENT } from '@/constants/settingsControls'
const props = defineProps<{ label: string; modelValue: number; min: number; max: number; step: number; disabled?: boolean }>()
const progress = computed(() => `${Math.min(SETTINGS_CONTROL_PERCENT, Math.max(0, (props.modelValue - props.min) / (props.max - props.min) * SETTINGS_CONTROL_PERCENT))}%`)
const emit = defineEmits<{ 'update:modelValue': [value: number] }>()
function change(event: Event): void {
  if (props.disabled || !(event.target instanceof HTMLInputElement)) return
  const value = event.target.valueAsNumber
  if (Number.isFinite(value) && event.target.validity.valid) emit('update:modelValue', value)
}
</script>

<template>
  <input class="gc-settings-slider" type="range" :aria-label="label" :value="modelValue" :min="min" :max="max" :step="step" :disabled="disabled" :style="{ '--gc-slider-progress': progress }" @input="change">
</template>

<style scoped>
.gc-settings-slider { min-width: 0; height: var(--gc-size-16); appearance: none; background: transparent; cursor: pointer; }
.gc-settings-slider::-webkit-slider-runnable-track { height: var(--gc-size-4); border-radius: var(--gc-size-3); background: linear-gradient(to right, var(--gc-ac) var(--gc-slider-progress), var(--gc-elev2) var(--gc-slider-progress)); }
.gc-settings-slider::-webkit-slider-thumb { appearance: none; width: var(--gc-size-14); height: var(--gc-size-14); margin-top: calc(-1 * var(--gc-size-5)); border: var(--gc-size-3) solid var(--gc-ac); border-radius: var(--gc-round); background: var(--gc-on-accent); }
.gc-settings-slider::-moz-range-track { height: var(--gc-size-4); border-radius: var(--gc-size-3); background: var(--gc-elev2); }
.gc-settings-slider::-moz-range-progress { height: var(--gc-size-4); background: var(--gc-ac); }
.gc-settings-slider::-moz-range-thumb { width: var(--gc-size-8); height: var(--gc-size-8); border: var(--gc-size-3) solid var(--gc-ac); border-radius: var(--gc-round); background: var(--gc-on-accent); }
.gc-settings-slider:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.gc-settings-slider:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
</style>
