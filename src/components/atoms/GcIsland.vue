<script setup lang="ts">
withDefaults(defineProps<{ as?: string }>(), { as: 'div' })
</script>

<template>
  <component :is="as" class="gc-island"><slot /></component>
</template>

<style scoped>
.gc-island {
  min-width: 0;
  border: var(--gc-size-1) solid var(--gc-island-border);
  border-radius: var(--gc-island-radius);
  background: var(--gc-island-background);
  box-shadow: var(--gc-island-shadow);
}
</style>
