<script setup lang="ts" generic="T extends string">
defineProps<{ label: string; modelValue: T; options: readonly { value: T; label: string; disabled?: boolean }[]; disabled?: boolean }>()
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
</script>

<template>
  <div class="gc-settings-segmented" role="group" :aria-label="label">
    <button v-for="option in options" :key="option.value" type="button" :aria-pressed="modelValue === option.value" :disabled="disabled || option.disabled" @click="emit('update:modelValue', option.value)">{{ option.label }}</button>
  </div>
</template>

<style scoped>
.gc-settings-segmented { display: inline-flex; flex-shrink: 0; padding: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-9); background: var(--gc-bg); }
.gc-settings-segmented button { min-height: var(--gc-size-26); padding: 0 var(--gc-size-11); border-radius: var(--gc-size-7); font-size: calc(var(--gc-size-12) + var(--gc-ui-font-offset)); color: var(--gc-tx3); }
.gc-settings-segmented button[aria-pressed='true'] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
button:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
</style>
