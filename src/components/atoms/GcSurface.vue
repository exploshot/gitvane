<script setup lang="ts">
import { ref } from 'vue'

withDefaults(defineProps<{
  as?: string
  variant?: 'standard' | 'island'
  tone?: 'raised' | 'sunken'
  padding?: 'none' | 'sm' | 'md'
}>(), { as: 'div', variant: 'standard', tone: 'raised', padding: 'none' })
const element = ref<HTMLElement | null>(null)
defineExpose({ getElement: () => element.value })
</script>

<template>
  <component :is="as" ref="element" class="gc-surface" :class="[`gc-surface--${variant}`, `gc-surface--${tone}`, `gc-surface--padding-${padding}`]"><slot /></component>
</template>

<style scoped>
.gc-surface {
  min-width: 0;
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-6);
}
.gc-surface.gc-surface--island {
  border-color: var(--gc-island-border);
  border-radius: var(--gc-island-radius);
  background: var(--gc-island-background);
  box-shadow: var(--gc-island-shadow);
}
.gc-surface--raised { background: var(--gc-elev); }
.gc-surface--sunken { background: var(--gc-bg); }
.gc-surface--padding-sm { padding: var(--gc-size-8); }
.gc-surface--padding-md { padding: var(--gc-size-12); }
</style>
