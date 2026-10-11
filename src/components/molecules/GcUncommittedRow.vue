<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, ref } from 'vue'
import type { GraphChangeCounts } from '@/composables/useGraphWorktrees'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { graphGridTemplate } from '@/composables/useGraphColumns'
import { SHELL_COPY } from '@/constants/copy'
import { COMMIT_ROW_HEIGHT_PX, COMMIT_GRAPH_LANE_COLORS, COMMIT_GRAPH_INVALID_LANE } from '@/constants/graph'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_WORKSPACE_COPY, GRAPH_WIP_HOVER_TINT } from '@/constants/graphWorkspace'
import { COMMIT_ROW_KEYS } from '@/constants/commitGraphRow'
import type { GraphColumnWidths } from '@/constants/graphWorkspace'

const props = withDefaults(defineProps<{
  lane?: number
  counts?: GraphChangeCounts; dimmed?: boolean; highlighted?: boolean; pending?: boolean
  changeCount: number; selected: boolean; path?: string; current?: boolean; widths?: GraphColumnWidths
}>(), { lane: 0, path: '', current: false, widths: () => ({ ...GRAPH_COLUMN_DEFAULTS }) })
const worktreeName = computed(() => props.path.split('/').filter(Boolean).at(-1) ?? '')
const laneColor = computed(() => {
  const color = COMMIT_GRAPH_LANE_COLORS[props.lane % COMMIT_GRAPH_LANE_COLORS.length]
  if (color === undefined) throw new RangeError(COMMIT_GRAPH_INVALID_LANE)
  return color
})
const emit = defineEmits<{ select: []; open: []; hover: [active: boolean] }>()
const rowRoot = ref<HTMLElement | null>(null)
const openButton = ref<InstanceType<typeof GcButton> | null>(null)

function onRowKeydown(event: KeyboardEvent): void {
  if (event.target !== event.currentTarget) return
  if (event.key === 'Enter' || event.key === ' ') {
    event.preventDefault()
    event.stopPropagation()
    emit('select')
    return
  }
  if (event.key !== COMMIT_ROW_KEYS.focusRefs || openButton.value === null || props.pending) return
  event.preventDefault()
  event.stopPropagation()
  openButton.value.focus()
}

function onOpenKeydown(event: KeyboardEvent): void {
  if (event.key !== COMMIT_ROW_KEYS.focusCommit) return
  event.preventDefault()
  event.stopPropagation()
  rowRoot.value?.focus()
}
</script>

<template>
  <div ref="rowRoot" data-uncommitted-row :data-worktree-path="path" :data-selected="selected" :class="[selected ? 'bg-acbg' : highlighted ? 'bg-elev' : 'hover:bg-elev']"
    :aria-label="GRAPH_WORKSPACE_COPY.inspect(path)" :aria-selected="selected" tabindex="0" role="row" @keydown="onRowKeydown" :data-hover-dimmed="dimmed" class="graph-hover-row group grid w-full items-center border-b border-bd2 text-left text-gc-12 focus-visible:outline focus-visible:outline-ac"
    :style="{ gridTemplateColumns: graphGridTemplate(widths), height: `${COMMIT_ROW_HEIGHT_PX}px`, '--wip-lane-color': laneColor, backgroundColor: highlighted ? GRAPH_WIP_HOVER_TINT : undefined }" @mouseenter="emit('hover', true)" @mouseleave="emit('hover', false)" @click="emit('select')">
    <span role="gridcell" :title="path" class="flex min-w-0 items-center gap-gc-5 overflow-hidden whitespace-nowrap px-gc-8 text-teal">
      <GcIcon name="worktree" size="tiny" />
    </span>
    <span role="gridcell" />
    <span role="gridcell" class="flex min-w-0 items-center gap-gc-8 overflow-hidden whitespace-nowrap px-gc-8">
      <span class="rounded-gc-3 border border-ref-amber-edge bg-ref-amber px-gc-4 text-gc-10 text-amber">{{ GRAPH_WORKSPACE_COPY.wip }}</span>
      <span v-if="counts" data-worktree-counts class="flex shrink-0 gap-gc-8 font-mono text-gc-10">
        <span v-if="counts.conflicted" class="text-red" :title="GRAPH_WORKSPACE_COPY.conflicted(counts.conflicted)">! {{ counts.conflicted }}</span>
        <span class="text-amber" :title="GRAPH_WORKSPACE_COPY.modified(counts.modified)">M {{ counts.modified }}</span>
        <span class="text-green" :title="GRAPH_WORKSPACE_COPY.added(counts.added)">+ {{ counts.added }}</span>
        <span class="text-red" :title="GRAPH_WORKSPACE_COPY.deleted(counts.deleted)">− {{ counts.deleted }}</span>
      </span>
      <span v-else class="truncate text-tx2">{{ SHELL_COPY.changes(changeCount) }}</span>
      <GcButton unstyled v-if="!current" ref="openButton" type="button" data-open-worktree tabindex="-1" :disabled="pending" class="invisible shrink-0 rounded-gc-3 px-gc-4 text-gc-10 text-ac2 group-hover:visible group-focus-within:visible inline-flex items-center gap-gc-3" @click.stop="emit('open')" @keydown="onOpenKeydown"><span>{{ GRAPH_WORKSPACE_COPY.openWorktree }}</span><GcIcon name="externalLink" aria-hidden="true" size="utility" /></GcButton>
      <span v-if="current" class="truncate text-gc-10 text-tx3">{{ GRAPH_WORKSPACE_COPY.current }}</span>
    </span>
    <span role="gridcell" :title="worktreeName" :class="widths.author === 0 ? 'invisible overflow-hidden' : 'px-gc-8'" class="min-w-0 truncate text-gc-10_5 text-tx3">{{ worktreeName }}</span>
    <span role="gridcell" /><span role="gridcell" />
  </div>
</template>
