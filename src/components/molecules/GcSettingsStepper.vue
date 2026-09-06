<script setup lang="ts">
import { SETTINGS_CONTROL_COPY } from '@/constants/settingsControls'
const props = defineProps<{ label: string; modelValue: number; min: number; max: number; step: number; disabled?: boolean }>()
const emit = defineEmits<{ 'update:modelValue': [value: number] }>()
function change(value: number): void {
  if (!props.disabled && Number.isFinite(value) && value >= props.min && value <= props.max) emit('update:modelValue', value)
}
function input(event: Event): void {
  if (event.target instanceof HTMLInputElement && event.target.validity.valid) change(event.target.valueAsNumber)
}
</script>

<template>
  <div class="gc-settings-stepper" role="group" :aria-label="label">
    <button type="button" :aria-label="SETTINGS_CONTROL_COPY.decrease(label)" :disabled="disabled || modelValue - step < min" @click="change(modelValue - step)">−</button>
    <input type="number" :aria-label="label" :value="modelValue" :min="min" :max="max" :step="step" :disabled="disabled" @change="input">
    <button type="button" :aria-label="SETTINGS_CONTROL_COPY.increase(label)" :disabled="disabled || modelValue + step > max" @click="change(modelValue + step)">+</button>
  </div>
</template>

<style scoped>
.gc-settings-stepper { display: inline-flex; flex: none; height: var(--gc-size-30); overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); }
button { width: var(--gc-size-28); flex: none; color: var(--gc-tx2); }
input { width: var(--gc-size-34); min-width: 0; border-inline: var(--gc-size-1) solid var(--gc-bd); background: transparent; text-align: center; font-family: var(--gc-font-mono); font-size: var(--gc-size-13); color: var(--gc-tx); appearance: textfield; }
input::-webkit-inner-spin-button { appearance: none; }
button:disabled, input:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
button:focus-visible, input:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
</style>
