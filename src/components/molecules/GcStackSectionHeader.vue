<script setup lang="ts">
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'

defineProps<{ label: string; count?: number | null }>()
</script>

<template>
  <div class="stack-section-header">
    <GcSectionLabel :label="label" />
    <span v-if="count !== undefined && count !== null" class="stack-section-count">{{ count }}</span>
    <span v-if="$slots.default" class="stack-section-action"><slot /></span>
  </div>
</template>

<style scoped>
.stack-section-header { display: flex; align-items: center; gap: var(--gc-size-8); min-height: var(--gc-size-20); min-width: 0; }
.stack-section-count { margin-left: auto; color: var(--gc-tx3); font: var(--gc-size-11) var(--gc-font-mono); }
.stack-section-action { display: inline-flex; align-items: center; margin-left: auto; }
</style>
