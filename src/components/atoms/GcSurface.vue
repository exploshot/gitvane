<script setup lang="ts">
import { ref } from 'vue'

withDefaults(defineProps<{
  as?: string
  variant?: 'standard' | 'island' | 'menu'
  tone?: 'raised' | 'sunken'
  padding?: 'none' | 'sm' | 'md'
}>(), { as: 'div', variant: 'standard', tone: 'raised', padding: 'none' })
const element = ref<HTMLElement | null>(null)
defineExpose({ getElement: () => element.value })
</script>

<template>
  <component :is="as" ref="element" class="gc-surface" :class="[`gc-surface--${variant}`, `gc-surface--${tone}`, `gc-surface--padding-${padding}`, { 'shadow-lg': variant === 'menu' }]"><slot /></component>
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
.gc-surface.gc-surface--menu { display: flex; flex-direction: column; padding: var(--gc-size-4); border-color: var(--gc-bd); background: var(--gc-panel); color: var(--gc-tx); }
.gc-surface--menu :deep([role="menuitem"]) { display: flex; width: 100%; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-6) var(--gc-size-8); border-radius: var(--gc-size-4); color: var(--gc-tx); text-align: left; white-space: nowrap; font-size: var(--gc-size-12); }
.gc-surface--menu :deep([role="menuitem"]:hover:not(:disabled):not([aria-disabled="true"])), .gc-surface--menu :deep([role="menuitem"]:focus-visible:not(:disabled):not([aria-disabled="true"])) { background: var(--gc-elev); }
.gc-surface--menu :deep([role="menuitem"]:disabled), .gc-surface--menu :deep([role="menuitem"][aria-disabled="true"]) { cursor: not-allowed; opacity: var(--gc-dimmed); }
.gc-surface--menu :deep([role="menuitem"][data-destructive]) { color: var(--gc-red); }
.gc-surface--menu :deep([role="separator"]) { margin: var(--gc-size-4) 0; border-top: var(--gc-size-1) solid var(--gc-bd); }
.gc-surface--raised { background: var(--gc-elev); }
.gc-surface--sunken { background: var(--gc-bg); }
.gc-surface--padding-sm { padding: var(--gc-size-8); }
.gc-surface--padding-md { padding: var(--gc-size-12); }
</style>
