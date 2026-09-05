<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'

import GcCommitGraphCanvas from '@/components/atoms/GcCommitGraphCanvas.vue'
import GcCommitGraphRow from '@/components/molecules/GcCommitGraphRow.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import { countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import { graphDisplayRows } from '@/composables/useGraphDisplayRows'
import type { GraphWorktree } from '@/composables/useGraphWorktrees'
import { COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_GRAPH_OVERSCAN_ROWS, COMMIT_GRAPH_PARTIAL_VIEWPORT_ROWS, COMMIT_GRAPH_RAIL_WIDTH_PX, COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import type { GraphColumnWidths } from '@/constants/graphWorkspace'
import type { BranchRef, CommitNode } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  commits: readonly CommitNode[]; refsBySha: ReadonlyMap<string, BranchRef[]>; selectedSha: string | null; now: number
  worktrees?: readonly GraphWorktree[]; selectedWorktree?: string | null; query?: string; widths?: GraphColumnWidths
}>(), { worktrees: () => [], selectedWorktree: null, query: '', widths: () => ({ ...GRAPH_COLUMN_DEFAULTS }) })
const emit = defineEmits<{ select: [sha: string]; inspectWorktree: [path: string]; railWidth: [width: number]; scrollbarWidth: [width: number] }>()
const containerRef = ref<HTMLDivElement | null>(null)
const scrollTop = ref(0)
const viewportHeight = ref(0)
let resizeObserver: ResizeObserver | null = null
const displayRows = computed(() => graphDisplayRows(props.commits, props.refsBySha, props.worktrees, props.query))
const worktreePathsByHead = computed(() => {
  const byHead = new Map<string, string[]>()
  for (const worktree of props.worktrees) {
    const paths = byHead.get(worktree.headOid)
    if (paths === undefined) byHead.set(worktree.headOid, [worktree.path])
    else paths.push(worktree.path)
  }
  return byHead
})
const layout = computed(() => displayRows.value.map((row) => row.graph))
const laneCount = computed(() => countCommitGraphLanes(layout.value))
const railWidthPx = computed(() => Math.max(COMMIT_GRAPH_RAIL_WIDTH_PX, laneCount.value * COMMIT_GRAPH_LANE_WIDTH_PX))
const totalHeightPx = computed(() => displayRows.value.length * COMMIT_ROW_HEIGHT_PX)
const widths = computed(() => ({ ...props.widths, graph: Math.max(props.widths.graph, railWidthPx.value) }))
const visibleRange = computed(() => {
  const first = Math.max(0, Math.floor(scrollTop.value / COMMIT_ROW_HEIGHT_PX) - COMMIT_GRAPH_OVERSCAN_ROWS)
  const visibleCount = Math.ceil(viewportHeight.value / COMMIT_ROW_HEIGHT_PX) + COMMIT_GRAPH_PARTIAL_VIEWPORT_ROWS + COMMIT_GRAPH_OVERSCAN_ROWS * 2
  return { first, last: Math.min(displayRows.value.length, first + visibleCount) }
})
const visibleRows = computed(() => displayRows.value.slice(visibleRange.value.first, visibleRange.value.last))
const visibleGraphRows = computed(() => visibleRows.value.map((row) => row.graph))
const edgeRows = computed(() => layout.value.filter((row) => row.edges.some((edge) =>
  Math.min(row.row, edge.parentRow) < visibleRange.value.last && Math.max(row.row, edge.parentRow) >= visibleRange.value.first)))
watch(railWidthPx, (width) => emit('railWidth', width), { immediate: true })
watch([displayRows, viewportHeight], () => {
  scrollTop.value = Math.min(scrollTop.value, Math.max(0, totalHeightPx.value - viewportHeight.value))
  if (containerRef.value !== null) containerRef.value.scrollTop = scrollTop.value
})
watch(() => props.query, () => {
  scrollTop.value = 0
  if (containerRef.value !== null) containerRef.value.scrollTop = 0
})
function onScroll(event: Event): void { scrollTop.value = (event.target as HTMLDivElement).scrollTop }
watch(containerRef, (el) => {
  resizeObserver?.disconnect()
  resizeObserver = null
  if (el === null) return
  viewportHeight.value = el.clientHeight
  emit('scrollbarWidth', Math.max(0, el.offsetWidth - el.clientWidth))
  resizeObserver = new ResizeObserver((entries) => {
    const entry = entries[0]
    if (entry !== undefined) viewportHeight.value = entry.contentRect.height
    emit('scrollbarWidth', Math.max(0, el.offsetWidth - el.clientWidth))
  })
  resizeObserver.observe(el)
})
onBeforeUnmount(() => { resizeObserver?.disconnect() })
</script>

<template>
  <div ref="containerRef" class="h-full overflow-y-auto" @scroll="onScroll">
    <p v-if="query.trim() && displayRows.length === 0" role="status" class="p-gc-14 text-gc-12 text-tx2">{{ GRAPH_WORKSPACE_COPY.noMatches }}</p>
    <div class="relative" :style="{ height: `${totalHeightPx}px` }">
      <GcCommitGraphCanvas :rows="visibleGraphRows" :edge-rows="edgeRows" :row-height="COMMIT_ROW_HEIGHT_PX" :row-offset="visibleRange.first" :lane-count="laneCount"
        class="absolute z-[1]" :style="{ top: `${visibleRange.first * COMMIT_ROW_HEIGHT_PX}px`, left: `${widths.refs}px` }" />
      <template v-for="row in visibleRows" :key="row.key">
        <GcCommitGraphRow v-if="row.kind === 'commit'" :commit="row.commit" :refs="refsBySha.get(row.commit.sha) ?? []"
          :worktree-paths="worktreePathsByHead.get(row.commit.sha) ?? []" :selected="row.commit.sha === selectedSha && selectedWorktree === null" :now="now" :widths="widths" class="absolute inset-x-0"
          :style="{ top: `${row.graph.row * COMMIT_ROW_HEIGHT_PX}px` }" @select="emit('select', $event)" />
        <GcUncommittedRow v-else :path="row.worktree.path" :branch-name="row.worktree.branchName" :change-count="row.worktree.changeCount"
          :current="row.worktree.isCurrent" :selected="row.worktree.path === selectedWorktree" :widths="widths" class="absolute inset-x-0"
          :style="{ top: `${row.graph.row * COMMIT_ROW_HEIGHT_PX}px` }" @select="emit('inspectWorktree', row.worktree.path)" />
      </template>
    </div>
  </div>
</template>
