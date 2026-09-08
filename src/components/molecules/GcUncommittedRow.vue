<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import { graphGridTemplate } from '@/composables/useGraphColumns'
import { SHELL_COPY } from '@/constants/copy'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import type { GraphColumnWidths } from '@/constants/graphWorkspace'

withDefaults(defineProps<{
  changeCount: number; selected: boolean; path?: string; branchName?: string | null; current?: boolean; widths?: GraphColumnWidths
}>(), { path: '', branchName: null, current: false, widths: () => ({ ...GRAPH_COLUMN_DEFAULTS }) })
const emit = defineEmits<{ select: [] }>()
</script>

<template>
  <button type="button" data-uncommitted-row :data-worktree-path="path" :data-selected="selected" :class="selected ? 'bg-acbg' : 'hover:bg-elev'"
    :aria-label="GRAPH_WORKSPACE_COPY.inspect(path)" class="grid w-full items-center border-b border-bd2 text-left text-gc-12 focus-visible:outline focus-visible:outline-ac"
    :style="{ gridTemplateColumns: graphGridTemplate(widths), height: `${COMMIT_ROW_HEIGHT_PX}px` }" @click="emit('select')">
    <span :title="path" class="flex min-w-0 items-center gap-gc-5 overflow-hidden whitespace-nowrap px-gc-8 text-teal">
      <GcIcon name="worktree" size="tiny" /><span class="min-w-0 truncate text-gc-11">{{ branchName ?? GRAPH_WORKSPACE_COPY.workingTree }}</span>
    </span>
    <span aria-hidden="true" />
    <span class="flex min-w-0 items-center gap-gc-8 overflow-hidden whitespace-nowrap px-gc-8">
      <span class="rounded-gc-3 border border-ref-amber-edge bg-ref-amber px-gc-4 text-gc-10 text-amber">{{ GRAPH_WORKSPACE_COPY.wip }}</span>
      <span class="truncate text-tx2">{{ SHELL_COPY.changes(changeCount) }}</span>
      <span v-if="current" class="truncate text-gc-10 text-tx3">{{ GRAPH_WORKSPACE_COPY.current }}</span>
    </span>
    <span :title="path" class="min-w-0 truncate px-gc-8 text-gc-10_5 text-tx3">{{ path }}</span>
    <span /><span />
  </button>
</template>
