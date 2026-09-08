<script setup lang="ts">
import GcIsland from '@/components/atoms/GcIsland.vue'
</script>

<template>
  <GcIsland as="header" class="workspace-toolbar" data-ui="workspace.toolbar"><slot /></GcIsland>
</template>

<style scoped>
.workspace-toolbar {
  display: flex;
  align-items: center;
  gap: var(--gc-size-12);
  height: var(--gc-workspace-toolbar-height);
  min-height: var(--gc-workspace-toolbar-height);
  max-height: var(--gc-workspace-toolbar-height);
  flex: none;
  padding: 0 var(--gc-size-12);
}
</style>
