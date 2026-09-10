<script setup lang="ts">
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'
import { graphGridTemplate } from '@/composables/useGraphColumns'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_COLUMN_IDS, GRAPH_COLUMN_MAXIMUMS, GRAPH_COLUMN_MINIMUMS, GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import type { GraphColumnId, GraphColumnWidths } from '@/constants/graphWorkspace'
import { RESIZE_HANDLE_GUTTER_TOKEN } from '@/constants/repositoryWorkbench'

const handleOffset = `calc(var(${RESIZE_HANDLE_GUTTER_TOKEN}) / -2)`

withDefaults(defineProps<{ widths?: GraphColumnWidths; requiredRail?: number }>(), {
  widths: () => ({ ...GRAPH_COLUMN_DEFAULTS }), requiredRail: GRAPH_COLUMN_MINIMUMS.graph,
})
defineEmits<{ resize: [column: GraphColumnId, width: number] }>()
</script>

<template>
  <div data-graph-header class="grid h-gc-28 shrink-0 border-b border-bd bg-panel text-gc-10 font-medium uppercase tracking-gc-column text-tx3" :style="{ gridTemplateColumns: graphGridTemplate(widths) }">
    <div v-for="column in GRAPH_COLUMN_IDS" :key="column" class="relative flex min-w-0 items-center px-gc-8">
      <span class="truncate">{{ GRAPH_WORKSPACE_COPY[column] }}</span>
      <GcResizeHandle
        :model-value="widths[column]" :min="column === 'graph' ? requiredRail : GRAPH_COLUMN_MINIMUMS[column]"
        :max="Math.max(widths[column], GRAPH_COLUMN_MAXIMUMS[column], column === 'graph' ? requiredRail : GRAPH_COLUMN_MINIMUMS[column])"
        :label="GRAPH_WORKSPACE_COPY.resize(GRAPH_WORKSPACE_COPY[column])"
        :style="{ position: 'absolute', right: handleOffset, top: 0, bottom: 0 }"
        @update:model-value="$emit('resize', column, $event)"
      />
    </div>
  </div>
</template>
