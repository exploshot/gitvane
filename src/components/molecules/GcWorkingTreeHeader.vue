<script setup lang="ts">
import { WORKING_TREE_COLUMN_IDS, WORKING_TREE_COPY, WORKING_TREE_GRID_TEMPLATE } from '@/constants/workingTree'
</script>

<template>
  <div
    role="row"
    data-working-tree-header
    class="grid h-gc-28 shrink-0 border-b border-bd bg-panel text-gc-10 font-medium uppercase tracking-gc-column text-tx3"
    :style="{ gridTemplateColumns: WORKING_TREE_GRID_TEMPLATE }"
  >
    <div v-for="column in WORKING_TREE_COLUMN_IDS" :key="column" role="columnheader" class="flex min-w-0 items-center px-gc-8">
      <span class="truncate">{{ WORKING_TREE_COPY.columns[column] }}</span>
    </div>
  </div>
</template>
