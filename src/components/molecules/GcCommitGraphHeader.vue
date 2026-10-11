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
  <div data-graph-header class="grid h-gc-28 shrink-0 border-b border-bd2 bg-panel text-gc-11 font-medium text-tx2" :style="{ gridTemplateColumns: graphGridTemplate(widths) }">
    <div v-for="column in GRAPH_COLUMN_IDS" :key="column" :data-graph-column="column" :aria-hidden="widths[column] === 0 ? true : undefined" class="relative flex min-w-0 items-center" :class="widths[column] === 0 ? 'overflow-hidden' : 'px-gc-8'">
      <span v-if="widths[column] > 0" class="min-w-0 truncate">{{ GRAPH_WORKSPACE_COPY[column] }}</span>
      <div v-if="column === 'sha' && $slots.trailing" class="ml-auto flex shrink-0 items-center"><slot name="trailing" /></div>
      <GcResizeHandle
        v-if="widths[column] > 0"
        :model-value="widths[column]" :min="column === 'graph' ? requiredRail : GRAPH_COLUMN_MINIMUMS[column]"
        :max="Math.max(widths[column], GRAPH_COLUMN_MAXIMUMS[column], column === 'graph' ? requiredRail : GRAPH_COLUMN_MINIMUMS[column])"
        :label="GRAPH_WORKSPACE_COPY.resize(GRAPH_WORKSPACE_COPY[column])"
        :style="{ position: 'absolute', right: handleOffset, top: 0, bottom: 0 }"
        @update:model-value="$emit('resize', column, $event)"
      />
    </div>
  </div>
</template>
