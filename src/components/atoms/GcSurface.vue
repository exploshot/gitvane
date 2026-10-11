<script setup lang="ts">
withDefaults(defineProps<{
  as?: string
  tone?: 'raised' | 'sunken'
  padding?: 'none' | 'sm' | 'md'
}>(), { as: 'div', tone: 'raised', padding: 'none' })
</script>

<template>
  <component :is="as" class="gc-surface" :class="[`gc-surface--${tone}`, `gc-surface--padding-${padding}`]"><slot /></component>
</template>

<style scoped>
.gc-surface {
  min-width: 0;
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-6);
}
.gc-surface--raised { background: var(--gc-elev); }
.gc-surface--sunken { background: var(--gc-bg); }
.gc-surface--padding-sm { padding: var(--gc-size-8); }
.gc-surface--padding-md { padding: var(--gc-size-12); }
</style>
