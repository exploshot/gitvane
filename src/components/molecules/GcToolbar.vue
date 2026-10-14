<script setup lang="ts">
import { TOOLBAR_DENSITY_CLASSES } from '@/constants/shell'
import GcSurface from '@/components/atoms/GcSurface.vue'

withDefaults(defineProps<{ label: string; density?: 'compact' | 'comfortable'; bordered?: boolean; surface?: boolean }>(), {
  density: 'comfortable',
  bordered: false,
  surface: false,
})
</script>

<template>
  <component :is="surface ? GcSurface : 'div'" :variant="surface ? 'island' : undefined" role="toolbar" :aria-label="label" class="gc-toolbar" :class="[TOOLBAR_DENSITY_CLASSES[density], { 'gc-toolbar-bordered': bordered }]">
    <div v-if="$slots.start" class="gc-toolbar-start"><slot name="start" /></div>
    <div v-if="$slots.center" class="gc-toolbar-center"><slot name="center" /></div>
    <div v-if="$slots.end" class="gc-toolbar-end"><slot name="end" /></div>
  </component>
</template>

<style scoped>
.gc-toolbar { display: flex; flex: none; align-items: center; min-width: 0; box-sizing: border-box; }
.gc-toolbar-bordered { border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.gc-toolbar-start, .gc-toolbar-center, .gc-toolbar-end { display: flex; align-items: center; min-width: 0; gap: inherit; }
.gc-toolbar-center { flex: 1; justify-content: center; }
.gc-toolbar-start:not(:has(+ .gc-toolbar-center)) { flex: 1 0 auto; }
.gc-toolbar-end { margin-left: auto; }
</style>
