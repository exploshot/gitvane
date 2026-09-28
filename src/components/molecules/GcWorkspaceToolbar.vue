<script setup lang="ts">
import GcIsland from '@/components/atoms/GcIsland.vue'
</script>

<template>
  <GcIsland as="header" class="workspace-toolbar" data-ui="workspace.toolbar"><slot /></GcIsland>
</template>

<style scoped>
.workspace-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--gc-size-12);
  height: auto;
  min-height: var(--gc-workspace-toolbar-height);
  flex: none;
  padding: var(--gc-size-4) var(--gc-size-12);
}
</style>
