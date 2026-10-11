<script setup lang="ts" generic="T extends string">
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
defineProps<{ label: string; modelValue: T; options: readonly { value: T; label: string; disabled?: boolean; status?: 'available' | 'missing'; statusLabel?: string }[]; disabled?: boolean }>()
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
</script>

<template>
  <GcSegmentedControl :label="label" :model-value="modelValue" :options="options" :disabled="disabled"
    @update:model-value="emit('update:modelValue', $event)" />
</template>
