<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
defineProps<{ title: string; subtitle?: string }>()
</script>

<template>
  <section class="insights-card" :aria-label="title">
    <header class="insights-frame-heading">
      <div><GcSectionHeader variant="panel" as="h3" :title="title" /><p v-if="subtitle" class="insights-muted">{{ subtitle }}</p></div>
      <div v-if="$slots.controls"><slot name="controls" /></div>
    </header>
    <slot />
    <div v-if="$slots.legend" class="insights-frame-legend"><slot name="legend" /></div>
  </section>
</template>

<style scoped>
.insights-card { min-width: 0; padding: var(--gc-size-16); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); }
.insights-frame-heading { display: flex; align-items: flex-start; justify-content: space-between; flex-wrap: wrap; gap: var(--gc-size-12); margin-bottom: var(--gc-size-14); }
.insights-muted { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-frame-legend { display: flex; align-items: center; justify-content: flex-end; gap: var(--gc-size-5); margin-top: var(--gc-size-12); color: var(--gc-tx3); font-size: var(--gc-size-10); }
</style>
