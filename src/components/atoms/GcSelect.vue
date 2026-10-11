<script setup lang="ts" generic="T extends string | number">
const props = withDefaults(defineProps<{ modelValue?: T | null; value?: T; size?: 'default' | 'compact' }>(), { size: 'default' })
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
</script>

<template>
  <select :value="props.modelValue ?? props.value" :class="{ 'gc-select-compact': size === 'compact' }" @change="emit('update:modelValue', ($event.target as HTMLSelectElement).value as T)"><slot /></select>
</template>

<style scoped>
.gc-select-compact { min-height: var(--gc-size-28); padding: var(--gc-size-4) var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); color: var(--gc-tx); font-size: var(--gc-size-12); }
.gc-select-compact:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
</style>
