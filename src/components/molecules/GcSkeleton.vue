<script setup lang="ts">
defineProps<{ label: string; lines: number }>()
</script>

<template>
  <div role="status" :aria-label="label" data-ui="skeleton" class="gc-skeleton">
    <span v-for="line in lines" :key="line" class="gc-skeleton-line" aria-hidden="true" />
  </div>
</template>

<style scoped>
.gc-skeleton { display: flex; flex-direction: column; gap: var(--gc-size-12); padding: var(--gc-size-16); }
.gc-skeleton-line { height: var(--gc-size-14); border-radius: var(--gc-size-4); background: var(--gc-elev2); }
</style>
