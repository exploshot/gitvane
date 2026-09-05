<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'

import GcCommitGraphCanvas from '@/components/atoms/GcCommitGraphCanvas.vue'
import GcCommitGraphRow from '@/components/molecules/GcCommitGraphRow.vue'
import { computeCommitGraphLayout, countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import {
  COMMIT_GRAPH_LANE_WIDTH_PX,
  COMMIT_GRAPH_OVERSCAN_ROWS,
  COMMIT_GRAPH_PARTIAL_VIEWPORT_ROWS,
  COMMIT_GRAPH_RAIL_WIDTH_PX,
  COMMIT_ROW_HEIGHT_PX,
} from '@/constants/graph'
import type { BranchRef, CommitNode } from '@/types/generated/bindings'

const props = defineProps<{
  commits: readonly CommitNode[]
  refsBySha: ReadonlyMap<string, BranchRef[]>
  selectedSha: string | null
  now: number
}>()

const emit = defineEmits<{ select: [sha: string] }>()

const containerRef = ref<HTMLDivElement | null>(null)
const scrollTop = ref(0)
const viewportHeight = ref(0)
let resizeObserver: ResizeObserver | null = null

const layout = computed(() => computeCommitGraphLayout(props.commits))
const laneCount = computed(() => countCommitGraphLanes(layout.value))
const railWidthPx = computed(() => Math.max(COMMIT_GRAPH_RAIL_WIDTH_PX, laneCount.value * COMMIT_GRAPH_LANE_WIDTH_PX))
const totalHeightPx = computed(() => props.commits.length * COMMIT_ROW_HEIGHT_PX)

const visibleRange = computed(() => {
  const first = Math.max(0, Math.floor(scrollTop.value / COMMIT_ROW_HEIGHT_PX) - COMMIT_GRAPH_OVERSCAN_ROWS)
  const visibleCount = Math.ceil(viewportHeight.value / COMMIT_ROW_HEIGHT_PX) + COMMIT_GRAPH_PARTIAL_VIEWPORT_ROWS + COMMIT_GRAPH_OVERSCAN_ROWS * 2
  const last = Math.min(props.commits.length, first + visibleCount)
  return { first, last }
})

const visibleRows = computed(() => layout.value.slice(visibleRange.value.first, visibleRange.value.last))

const edgeRows = computed(() => layout.value.filter((row) => row.edges.some((edge) =>
  Math.min(row.row, edge.parentRow) < visibleRange.value.last
  && Math.max(row.row, edge.parentRow) >= visibleRange.value.first,
)))

watch([() => props.commits, viewportHeight], () => {
  const maximumScrollTop = Math.max(0, totalHeightPx.value - viewportHeight.value)
  scrollTop.value = Math.min(scrollTop.value, maximumScrollTop)
  if (containerRef.value !== null) containerRef.value.scrollTop = scrollTop.value
})

function onScroll(event: Event): void {
  scrollTop.value = (event.target as HTMLDivElement).scrollTop
}

watch(containerRef, (el) => {
  resizeObserver?.disconnect()
  resizeObserver = null
  if (el === null) return
  viewportHeight.value = el.clientHeight
  resizeObserver = new ResizeObserver((entries) => {
    const entry = entries[0]
    if (entry !== undefined) viewportHeight.value = entry.contentRect.height
  })
  resizeObserver.observe(el)
})

onBeforeUnmount(() => {
  resizeObserver?.disconnect()
})
</script>

<template>
  <div ref="containerRef" class="h-full overflow-y-auto" @scroll="onScroll">
    <div class="relative" :style="{ height: `${totalHeightPx}px` }">
      <GcCommitGraphCanvas
        :rows="visibleRows"
        :edge-rows="edgeRows"
        :row-height="COMMIT_ROW_HEIGHT_PX"
        :row-offset="visibleRange.first"
        :lane-count="laneCount"
        class="absolute left-0"
        :style="{ top: `${visibleRange.first * COMMIT_ROW_HEIGHT_PX}px`, width: `${railWidthPx}px` }"
      />
      <GcCommitGraphRow
        v-for="graphRow in visibleRows"
        :key="graphRow.sha"
        :commit="commits[graphRow.row]!"
        :refs="refsBySha.get(graphRow.sha) ?? []"
        :selected="graphRow.sha === selectedSha"
        :now="now"
        class="absolute right-0"
        :style="{ top: `${graphRow.row * COMMIT_ROW_HEIGHT_PX}px`, height: `${COMMIT_ROW_HEIGHT_PX}px`, left: `${railWidthPx}px` }"
        @select="emit('select', $event)"
      />
    </div>
  </div>
</template>
