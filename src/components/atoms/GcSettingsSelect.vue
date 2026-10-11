<script setup lang="ts" generic="T extends string">
import GcSelect from '@/components/atoms/GcSelect.vue'
defineProps<{ label: string; options: readonly { value: T; label: string; disabled?: boolean }[]; disabled?: boolean }>()
const model = defineModel<T>({ required: true })
</script>

<template>
  <GcSelect :model-value="model" @update:model-value="model = $event as T" class="gc-settings-select" :aria-label="label" :disabled="disabled">
    <option v-for="option in options" :key="option.value" :value="option.value" :disabled="option.disabled">{{ option.label }}</option>
  </GcSelect>
</template>

<style scoped>
.gc-settings-select { min-width: 0; height: var(--gc-size-30); padding: 0 var(--gc-size-11); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); color: var(--gc-tx); font-size: var(--gc-size-12_5); }
.gc-settings-select:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.gc-settings-select:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
</style>
