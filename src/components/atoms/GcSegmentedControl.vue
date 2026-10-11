<script setup lang="ts" generic="T extends string">
import GcButton from '@/components/atoms/GcButton.vue'
defineProps<{ label: string; modelValue: T; options: readonly { value: T; label: string; disabled?: boolean; dataUi?: string }[]; disabled?: boolean }>()
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
</script>

<template>
  <div class="gc-segmented-control" role="group" :aria-label="label">
    <GcButton v-for="option in options" :key="option.value" :aria-pressed="modelValue === option.value" :data-ui="option.dataUi"
      :disabled="disabled || option.disabled" @click="emit('update:modelValue', option.value)">{{ option.label }}</GcButton>
  </div>
</template>

<style scoped>
.gc-segmented-control { display: inline-flex; flex-shrink: 0; height: var(--gc-size-34); padding: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-9); background: var(--gc-bg); }
.gc-segmented-control button { height: var(--gc-size-28); min-height: var(--gc-size-28); padding: 0 var(--gc-size-11); border-color: transparent; border-radius: var(--gc-size-7); background: transparent; font-size: calc(var(--gc-size-12) + var(--gc-ui-font-offset)); color: var(--gc-tx3); }
.gc-segmented-control button[aria-pressed='true'] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.gc-segmented-control button:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
.gc-segmented-control button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
</style>
