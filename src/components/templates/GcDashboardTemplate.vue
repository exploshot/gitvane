<script setup lang="ts">
import { computed, useSlots } from 'vue'

import GcIsland from '@/components/atoms/GcIsland.vue'
import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'

const slots = useSlots()
const hasToolbar = computed(() => slots.toolbar !== undefined)
</script>

<template>
  <div class="dashboard-stage">
    <GcWorkspaceToolbar v-if="hasToolbar"><slot name="toolbar" /></GcWorkspaceToolbar>
    <div class="dashboard-content">
      <GcIsland class="flex flex-wrap items-center justify-between gap-gc-12 p-gc-16"><slot name="header" /></GcIsland>
      <div class="grid min-w-0 grid-cols-1 items-start gap-gc-16 lg:grid-cols-[var(--gc-dashboard-columns)]">
        <section class="min-w-0"><slot name="repositories" /></section>
        <div class="flex min-w-0 flex-col gap-gc-16"><slot name="attention" /><slot name="connections" /></div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.dashboard-stage { height: 100%; min-height: 0; display: flex; flex-direction: column; gap: var(--gc-island-gap); }
.dashboard-content { display: flex; flex-direction: column; gap: var(--gc-size-18); min-height: 0; overflow: auto; }
</style>
