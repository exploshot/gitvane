<script setup lang="ts">
import GcTabs from '@/components/molecules/GcTabs.vue'
import { DIFF_LAYOUT_COPY, DIFF_LAYOUT_OPTIONS } from '@/constants/diffLayout'
import type { DiffMode } from '@/constants/repositoryWorkbench'

defineProps<{ modelValue: DiffMode; disabled?: boolean }>()
const emit = defineEmits<{ 'update:modelValue': [value: DiffMode] }>()
</script>

<template>
  <GcTabs
    :label="DIFF_LAYOUT_COPY.label"
    :model-value="modelValue"
    :tabs="DIFF_LAYOUT_OPTIONS"
    :disabled="disabled"
    size="compact"
    @update:model-value="emit('update:modelValue', $event)"
  />
</template>
