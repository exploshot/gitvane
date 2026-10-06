<script setup lang="ts">
import { useGraphHover } from '@/composables/useGraphHover'
import { computed, inject, nextTick, onBeforeUnmount, ref, watch } from 'vue'

import GcCommitGraphCanvas from '@/components/atoms/GcCommitGraphCanvas.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcCommitGraphRow from '@/components/molecules/GcCommitGraphRow.vue'
import GcCommitHovercard from '@/components/molecules/GcCommitHovercard.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import { graphEdgeIndex } from '@/composables/graphEdgeIndex'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { issueReferences } from '@/composables/issueReferences'
import { countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import type { GraphDisplayRow, GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import { graphDisplayRows, graphFilterDisplayRows, graphLayoutMatches } from '@/composables/useGraphDisplayRows'
import type { GraphWorktree } from '@/composables/useGraphWorktrees'
import type { GraphRefRequest, GraphRefWorktree } from '@/composables/useGraphRefMenu'
import type { CommitActionRequest } from '@/constants/commitActions'
import type { HistoryReorderDrop } from '@/composables/historyReorder'
import { useHistoryReorderModifier } from '@/composables/useHistoryReorderModifier'
import { HISTORY_REORDER_COPY, HISTORY_REORDER_DRAG_DATA, HISTORY_REORDER_TOP_HALF } from '@/constants/historyReorder'
import { useScrollbarWidth } from '@/composables/useScrollbarWidth'
import { COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_GRAPH_NAVIGATION_KEYS, COMMIT_GRAPH_OVERSCAN_ROWS, COMMIT_GRAPH_PARTIAL_VIEWPORT_ROWS, COMMIT_GRAPH_RAIL_WIDTH_PX, COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE, COMMIT_ROW_HEIGHT_PX, COMMIT_GRAPH_VISIBLE_LANE_LIMIT, COMMIT_GRAPH_OVERFLOW_COPY, renderedGraphLaneCount } from '@/constants/graph'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_WORKSPACE_COPY, GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import { COMMIT_HOVER } from '@/constants/commitHover'
import type { GraphColumnWidths } from '@/constants/graphWorkspace'
import type { BranchRef, CommitNode, GraphLayoutRow } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  commits: readonly CommitNode[]; layout: readonly GraphLayoutRow[]; refsBySha: ReadonlyMap<string, BranchRef[]>; selectedSha: string | null; now: number
  repositoryKey?: string | null; contextKey?: string | null; worktreeBranches?: readonly GraphRefWorktree[]; refActionPending?: boolean; refActionError?: string | null
  suppressRevealNotice?: boolean; revealTarget?: GraphRevealTarget | null; worktrees?: readonly GraphWorktree[]; selectedWorktree?: string | null; query?: string; widths?: GraphColumnWidths
  pinnedRef?: string | null; pinnedSha?: string | null; canLoadMore?: boolean; loadingMore?: boolean; searchComplete?: boolean
  reorderableShas?: ReadonlySet<string>; reorderReason?: string | null; compareSha?: string | null
}>(), { compareSha: null, repositoryKey: null, contextKey: null, worktreeBranches: () => [], refActionPending: false, refActionError: null, suppressRevealNotice: false, revealTarget: null, worktrees: () => [], selectedWorktree: null, query: '', widths: () => ({ ...GRAPH_COLUMN_DEFAULTS }), pinnedRef: null, pinnedSha: null, canLoadMore: false, loadingMore: false, searchComplete: true, reorderableShas: () => new Set<string>(), reorderReason: null })
const emit = defineEmits<{ switchRef: [request: GraphRefRequest]; openRefWorktree: [request: GraphRefRequest]; commitAction: [request: CommitActionRequest]; select: [sha: string]; inspectWorktree: [path: string]; openWorktree: [request: { path: string; contextKey: string | null; repositoryKey: string | null }]; railWidth: [width: number]; scrollbarWidth: [width: number]; overflowLanes: [count: number]; loadMore: []; reorder: [drop: HistoryReorderDrop] }>()
const containerRef = ref<HTMLElement | null>(null)
const issueHover = inject(ISSUE_HOVER_CONTEXT, null)
const commitCard = ref<{ commit: CommitNode; anchor: HTMLElement } | null>(null)
let commitOpenTimer: ReturnType<typeof setTimeout> | null = null
let commitCloseTimer: ReturnType<typeof setTimeout> | null = null
function cancelCommitOpen(): void {
  if (commitOpenTimer !== null) clearTimeout(commitOpenTimer)
  commitOpenTimer = null
}
function cancelCommitClose(): void {
  if (commitCloseTimer !== null) clearTimeout(commitCloseTimer)
  commitCloseTimer = null
}
function dismissCommit(): void {
  cancelCommitOpen()
  cancelCommitClose()
  commitCard.value = null
  document.removeEventListener('keydown', onCommitKeydown)
  document.removeEventListener('scroll', onCommitScroll, true)
}
function onCommitKeydown(event: KeyboardEvent): void {
  if (event.key === 'Escape') dismissCommit()
}
function onCommitScroll(event: Event): void {
  if (!(event.target instanceof Element) || event.target.closest('[data-commit-hovercard]') === null) dismissCommit()
}
function onCommitHover(commit: CommitNode, anchor: HTMLElement | null): void {
  if (anchor === null) { cancelCommitOpen(); scheduleCommitClose(); return }
  cancelCommitClose()
  if (commitCard.value?.anchor === anchor) return
  dismissCommit()
  issueHover?.dismiss()
  commitOpenTimer = setTimeout(() => {
    commitOpenTimer = null
    if (!anchor.isConnected) return
    issueHover?.dismiss()
    commitCard.value = { commit, anchor }
    document.addEventListener('keydown', onCommitKeydown)
    document.addEventListener('scroll', onCommitScroll, true)
  }, COMMIT_HOVER.delayMs)
}
function scheduleCommitClose(): void {
  if (commitCard.value === null) return
  cancelCommitClose()
  commitCloseTimer = setTimeout(dismissCommit, COMMIT_HOVER.closeDelayMs)
}
function openCommitIssue(): void {
  commitCard.value?.anchor.closest('[data-commit-row]')?.querySelector<HTMLButtonElement>('.issue-pill')?.focus()
}
const commitIssueId = computed(() => commitCard.value === null || issueHover === null ? null
  : issueReferences(commitCard.value.commit.summary, issueHover.bindings.value, issueHover.provider.value)[0]?.issueId ?? null)
const scrollTop = ref(0)
const viewportHeight = ref(0)
let pendingReveal = false
const revealUnavailable = ref(false)
const baseRows = computed(() => graphDisplayRows(props.commits, new Map(), props.worktrees, props.layout))
let previousBaseRows: GraphDisplayRow[] | null = null
let previousDisplayRows: GraphDisplayRow[] | null = null
const displayRows = computed(() => {
  const base = baseRows.value
  const rows = graphFilterDisplayRows(base, props.refsBySha, props.query, previousBaseRows === base ? previousDisplayRows : null)
  previousBaseRows = base
  previousDisplayRows = rows
  return rows
})
const worktreePathsByHead = computed(() => {
  const byHead = new Map<string, string[]>()
  for (const worktree of props.worktrees) {
    const paths = byHead.get(worktree.headOid)
    if (paths === undefined) byHead.set(worktree.headOid, [worktree.path])
    else paths.push(worktree.path)
  }
  return byHead
})
const selectedWorktreeHead = computed(() => props.worktrees.find(tree => tree.path === props.selectedWorktree)?.headOid)
const selectedWorktreeHasRow = computed(() => displayRows.value.some(row => row.kind === 'worktree' && row.worktree.path === props.selectedWorktree))
function revealSelection(): void {
  if (!pendingReveal || props.revealTarget === null) return
  const target = props.revealTarget
  let index = displayRows.value.findIndex(row => target.kind === 'commit'
    ? row.kind === 'commit' && row.commit.sha === target.sha
    : row.kind === 'worktree' && row.worktree.path === target.path)
  if (index < 0 && target.kind === 'worktree') {
    const head = props.worktrees.find(tree => tree.path === target.path)?.headOid
    index = displayRows.value.findIndex(row => row.kind === 'commit' && row.commit.sha === head)
  }
  revealUnavailable.value = index < 0
  if (index < 0 || viewportHeight.value <= 0 || containerRef.value === null) return
  pendingReveal = false
  const contextAbove = Math.min(COMMIT_ROW_HEIGHT_PX, Math.max(0, (viewportHeight.value - COMMIT_ROW_HEIGHT_PX) / 2))
  const targetTop = index * COMMIT_ROW_HEIGHT_PX - contextAbove
  scrollTop.value = Math.max(0, Math.min(targetTop, totalHeightPx.value - viewportHeight.value))
  containerRef.value.scrollTop = scrollTop.value
}
const displayLayout = computed(() => displayRows.value.map((row) => row.graph))
const laneCount = computed(() => countCommitGraphLanes(displayLayout.value))
const railWidthPx = computed(() => Math.max(COMMIT_GRAPH_RAIL_WIDTH_PX, renderedGraphLaneCount(laneCount.value) * COMMIT_GRAPH_LANE_WIDTH_PX))
const totalHeightPx = computed(() => displayRows.value.length * COMMIT_ROW_HEIGHT_PX)
const widths = computed(() => ({ ...props.widths, graph: Math.max(props.widths.graph, railWidthPx.value) }))
const firstVisibleRow = computed(() => Math.max(0, Math.floor(scrollTop.value / COMMIT_ROW_HEIGHT_PX) - COMMIT_GRAPH_OVERSCAN_ROWS))
const visibleRowCount = computed(() => Math.ceil(viewportHeight.value / COMMIT_ROW_HEIGHT_PX) + COMMIT_GRAPH_PARTIAL_VIEWPORT_ROWS + COMMIT_GRAPH_OVERSCAN_ROWS * 2)
const visibleRange = computed(() => ({
  first: firstVisibleRow.value, last: Math.min(displayRows.value.length, firstVisibleRow.value + visibleRowCount.value),
}))
const visibleRows = computed(() => displayRows.value.slice(visibleRange.value.first, visibleRange.value.last))
const dragSource = ref<string | null>(null)
const dragTarget = ref<{ sha: string; index: number; before: boolean } | null>(null)
const dragControlHeld = ref(false)
const reorderModifierHeld = useHistoryReorderModifier()
const dragReason = computed(() => {
  const source = dragSource.value
  if (source === null) return null
  if (!dragControlHeld.value) return HISTORY_REORDER_COPY.holdControl
  if (props.reorderReason !== null) return props.reorderReason
  const target = dragTarget.value
  return !props.reorderableShas.has(source) || target !== null && !props.reorderableShas.has(target.sha)
    ? HISTORY_REORDER_COPY.boundary : null
})
function onDragStart(event: DragEvent): void {
  const target = event.target
  const row = target instanceof Element ? target.closest<HTMLElement>('[data-commit-row]') : null
  const sha = row?.dataset.commitSha
  if (!event.ctrlKey || sha === undefined || target instanceof Element && target.closest('[data-ref-column]') !== null) {
    onDragEnd()
    event.preventDefault()
    return
  }
  dragSource.value = sha
  dragControlHeld.value = true
  event.dataTransfer?.setData(HISTORY_REORDER_DRAG_DATA, sha)
  if (event.dataTransfer !== null) event.dataTransfer.effectAllowed = 'move'
  window.addEventListener('dragend', onDragEnd)
  window.addEventListener('drop', onDragEnd)
}
function onDragOver(event: DragEvent): void {
  if (dragSource.value === null || containerRef.value === null) return
  event.preventDefault()
  dragControlHeld.value = event.ctrlKey
  const y = event.clientY - containerRef.value.getBoundingClientRect().top + scrollTop.value
  const index = Math.floor(y / COMMIT_ROW_HEIGHT_PX)
  const row = displayRows.value[index]
  dragTarget.value = row?.kind === 'commit' ? { sha: row.commit.sha, index, before: y / COMMIT_ROW_HEIGHT_PX - index < HISTORY_REORDER_TOP_HALF } : null
  if (event.dataTransfer !== null) event.dataTransfer.dropEffect = dragReason.value === null && dragTarget.value !== null ? 'move' : 'none'
}
function onDrop(event: DragEvent): void {
  if (dragSource.value === null) return
  onDragOver(event)
  event.preventDefault()
  const target = dragTarget.value
  if (target !== null && dragReason.value === null && target.sha !== dragSource.value) emit('reorder', { sourceSha: dragSource.value, targetSha: target.sha, before: target.before })
  onDragEnd()
}
function onDragEnd(): void {
  dragSource.value = null
  dragTarget.value = null
  dragControlHeld.value = false
  window.removeEventListener('dragend', onDragEnd)
  window.removeEventListener('drop', onDragEnd)
}
onBeforeUnmount(() => { onDragEnd(); dismissCommit() })
watch(() => [props.repositoryKey, props.contextKey, props.query, props.commits], dismissCommit)
const layoutMatchesCommits = computed(() => graphLayoutMatches(props.commits, props.layout))
const hoverNodes = computed(() => layoutMatchesCommits.value ? displayRows.value.slice(firstVisibleRow.value, firstVisibleRow.value + GRAPH_HOVER_NODE_LIMIT).map(row => row.kind === 'commit' ? row.commit : { sha: row.key, parents: [row.worktree.headOid] }) : [])
const hover = useGraphHover(hoverNodes, computed(() => JSON.stringify([props.repositoryKey, props.contextKey, props.query])))
const visibleGraphRows = computed(() => visibleRows.value.map((row) => row.graph))
const indexedEdges = computed(() => graphEdgeIndex(displayLayout.value))
const edgeRows = computed(() => indexedEdges.value(visibleRange.value.first, visibleRange.value.last))
watch(laneCount, count => emit('overflowLanes', Math.max(0, count - COMMIT_GRAPH_VISIBLE_LANE_LIMIT)), { immediate: true })
watch(railWidthPx, (width) => emit('railWidth', width), { immediate: true })
watch([displayRows, viewportHeight], () => {
  scrollTop.value = Math.min(scrollTop.value, Math.max(0, totalHeightPx.value - viewportHeight.value))
  if (containerRef.value !== null) containerRef.value.scrollTop = scrollTop.value
})
let requestedPopulation: string | null = null
watch(() => props.query, () => {
  scrollTop.value = 0
  if (containerRef.value !== null) containerRef.value.scrollTop = 0
})
watch(() => props.revealTarget, target => {
  pendingReveal = target !== null
  revealUnavailable.value = false
  revealSelection()
}, { flush: 'post', immediate: true })
watch([displayRows, viewportHeight], revealSelection, { flush: 'post' })
function checkScrollThreshold(): void {
  if (!props.canLoadMore || props.loadingMore) return
  if (!props.query.trim() && (viewportHeight.value <= 0 || totalHeightPx.value - scrollTop.value - viewportHeight.value > viewportHeight.value * 3)) return
  const population = JSON.stringify([props.contextKey, props.query, props.commits.length])
  if (requestedPopulation === population) return
  requestedPopulation = population
  emit('loadMore')
}
watch([() => props.commits.length, () => props.loadingMore, () => props.canLoadMore, () => props.query, () => props.contextKey], () => {
  if (props.query.trim()) checkScrollThreshold()
}, { immediate: true })
function onScroll(event: Event): void {
  dismissCommit()
  scrollTop.value = (event.target as HTMLDivElement).scrollTop
  checkScrollThreshold()
}
const activeRefSha = ref<string | null>(null)
const focusedKey = ref<string | null>(null)
const focusedIndex = computed(() => {
  const rows = displayRows.value
  if (rows.length === 0) return -1
  const key = focusedKey.value
  const byKey = key === null ? -1 : rows.findIndex(row => row.key === key)
  if (byKey >= 0) return byKey
  const bySelection = rows.findIndex(row => row.kind === 'commit' && row.commit.sha === props.selectedSha)
  return bySelection >= 0 ? bySelection : 0
})
const focusedRowMounted = computed(() => focusedIndex.value >= visibleRange.value.first && focusedIndex.value < visibleRange.value.last)
function scrollRowIntoView(index: number): void {
  const container = containerRef.value
  if (container === null || viewportHeight.value <= 0) return
  const top = index * COMMIT_ROW_HEIGHT_PX
  const bottom = top + COMMIT_ROW_HEIGHT_PX
  const target = top < scrollTop.value ? top : bottom > scrollTop.value + viewportHeight.value ? bottom - viewportHeight.value : scrollTop.value
  scrollTop.value = Math.max(0, Math.min(target, Math.max(0, totalHeightPx.value - viewportHeight.value)))
  container.scrollTop = scrollTop.value
  checkScrollThreshold()
}
async function focusRow(index: number): Promise<void> {
  await nextTick()
  containerRef.value?.querySelector<HTMLElement>(`[${COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE}="${index}"]`)?.focus()
}
function navigationTarget(key: string, index: number, count: number): number | null {
  if (key === COMMIT_GRAPH_NAVIGATION_KEYS.down) return index + 1
  if (key === COMMIT_GRAPH_NAVIGATION_KEYS.up) return index - 1
  if (key === COMMIT_GRAPH_NAVIGATION_KEYS.first) return 0
  if (key === COMMIT_GRAPH_NAVIGATION_KEYS.last) return count - 1
  return null
}
function onKeydown(event: KeyboardEvent): void {
  const rows = displayRows.value
  const target = navigationTarget(event.key, focusedIndex.value, rows.length)
  if (target === null || rows.length === 0) return
  event.preventDefault()
  const index = Math.max(0, Math.min(rows.length - 1, target))
  const row = rows[index]
  if (row === undefined) return
  focusedKey.value = row.key
  scrollRowIntoView(index)
  void focusRow(index)
}
function onFocusIn(event: FocusEvent): void {
  const attribute = (event.target as HTMLElement | null)?.closest(`[${COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE}]`)?.getAttribute(COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE)
  if (attribute === null || attribute === undefined) {
    const sha = (event.target as HTMLElement | null)?.closest('[data-commit-sha]')?.getAttribute('data-commit-sha')
    const commit = displayRows.value.find(row => row.kind === 'commit' && row.commit.sha === sha)
    if (commit !== undefined) focusedKey.value = commit.key
    return
  }
  const row = displayRows.value[Number(attribute)]
  if (row !== undefined) focusedKey.value = row.key
}
const scrollbarWidth = useScrollbarWidth(containerRef, (element, entries) => {
  if (entries === null) {
    viewportHeight.value = element.clientHeight
    return
  }
  const entry = entries[0]
  if (entry !== undefined) viewportHeight.value = entry.contentRect.height
})
watch(scrollbarWidth, (width) => emit('scrollbarWidth', width), { immediate: true })
</script>

<template>
  <div ref="containerRef" data-ui="history-scroll" class="relative h-full overflow-y-auto focus-visible:outline focus-visible:outline-ac"
    role="group" :tabindex="displayRows.length > 0 && !focusedRowMounted ? 0 : -1" :aria-label="GRAPH_WORKSPACE_COPY.history" :aria-description="`${HISTORY_REORDER_COPY.holdControl} ${HISTORY_REORDER_COPY.keyboard}`"
    @scroll="hover.leave(); onScroll($event)" @keydown="onKeydown" @focusin="onFocusIn" @dragstart="onDragStart" @dragover="onDragOver" @drop="onDrop" @dragend="onDragEnd">
    <p v-if="dragSource !== null" role="status" data-reorder-status class="sticky top-0 z-20 h-0 text-gc-12" :class="dragReason === null ? 'text-ac2' : 'text-red'"><span class="absolute bg-panel p-gc-8">{{ dragReason ?? HISTORY_REORDER_COPY.drop }} {{ HISTORY_REORDER_COPY.keyboard }}</span></p>
    <p v-if="revealUnavailable && !suppressRevealNotice" role="status" class="sticky top-0 z-10 h-0 text-gc-12 text-tx2"><span class="absolute bg-panel p-gc-8">{{ GRAPH_WORKSPACE_COPY.revealUnavailable }}</span></p>
    <p v-if="query.trim() && !searchComplete" role="status" class="p-gc-14 text-gc-12 text-tx2">{{ GRAPH_WORKSPACE_COPY.searchIncomplete }}</p>
    <p v-else-if="query.trim() && displayRows.length === 0" role="status" class="p-gc-14 text-gc-12 text-tx2">{{ GRAPH_WORKSPACE_COPY.noMatches }}</p>
    <div data-ui="history-content" class="relative" :style="{ height: `${totalHeightPx}px` }">
      <div v-if="dragTarget !== null" data-reorder-indicator class="pointer-events-none absolute inset-x-0 z-20 border-t-2" :class="dragReason === null ? 'border-ac' : 'border-red'" :style="{ top: `${(dragTarget.index + (dragTarget.before ? 0 : 1)) * COMMIT_ROW_HEIGHT_PX}px` }" />
      <GcCommitGraphCanvas :dimmed-shas="hover.dimmed.value" :dim-unrelated="hover.dimUnrelated.value" :ancestry="hover.ancestry.value" :rows="visibleGraphRows" :edge-rows="edgeRows" :row-height="COMMIT_ROW_HEIGHT_PX" :row-offset="visibleRange.first" :lane-count="laneCount"
        class="absolute z-[1]" :style="{ top: `${visibleRange.first * COMMIT_ROW_HEIGHT_PX}px`, left: `${widths.refs}px` }" />
      <template v-for="row in visibleRows" :key="row.key">
        <GcCommitGraphRow v-if="row.kind === 'commit'" :commit="row.commit" :reorder-modifier-held="reorderModifierHeld" @hover="$event === null ? hover.leave() : hover.enter($event)" :dimmed="hover.dimmed.value.has(row.commit.sha)" :highlighted="hover.ancestry.value?.has(row.commit.sha)" :hover-origin="hover.target.value === row.commit.sha" :refs="refsBySha.get(row.commit.sha) ?? []"
          :repository-key="repositoryKey" :context-key="contextKey" :worktree-branches="worktreeBranches" :ref-action-pending="refActionPending" :ref-action-error="refActionError" :active-ref-sha="activeRefSha" :pinned-ref="pinnedRef"
          @ref-menu-open="activeRefSha = $event; dismissCommit()" @switch-ref="emit('switchRef', $event)" @open-ref-worktree="emit('openRefWorktree', $event)" @commit-action="emit('commitAction', $event)"
          @commit-hover="onCommitHover(row.commit, $event)" @issue-hover="dismissCommit()"
          :worktree-paths="worktreePathsByHead.get(row.commit.sha) ?? []" :selected="(selectedWorktree === null ? row.commit.sha === selectedSha : !selectedWorktreeHasRow && row.commit.sha === selectedWorktreeHead) || row.commit.sha === compareSha" :now="now" :widths="widths" class="absolute inset-x-0"
          :[COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE]="row.graph.row" :tabindex="row.graph.row === focusedIndex ? 0 : -1"
          :style="{ top: `${row.graph.row * COMMIT_ROW_HEIGHT_PX}px` }" @select="emit('select', $event)" />
        <GcUncommittedRow :lane="row.graph.lane" v-else :path="row.worktree.path" :counts="row.worktree.counts" :pending="refActionPending" :change-count="row.worktree.changeCount"
          :current="row.worktree.isCurrent" :selected="row.worktree.path === selectedWorktree" :widths="widths" class="absolute inset-x-0"
          :[COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE]="row.graph.row" :tabindex="row.graph.row === focusedIndex ? 0 : -1"
          :style="{ top: `${row.graph.row * COMMIT_ROW_HEIGHT_PX}px` }" @hover="$event ? hover.enter(`worktree:${row.worktree.path}`) : hover.leave()" :dimmed="hover.dimmed.value.has(`worktree:${row.worktree.path}`)" :highlighted="hover.target.value === `worktree:${row.worktree.path}`" @open="emit('openWorktree', { path: row.worktree.path, repositoryKey, contextKey })" @select="emit('inspectWorktree', row.worktree.path)" />
        <div v-if="row.graph.lane >= COMMIT_GRAPH_VISIBLE_LANE_LIMIT" class="absolute z-[2]" :style="{ top: `${row.graph.row * COMMIT_ROW_HEIGHT_PX}px`, left: `${widths.refs + COMMIT_GRAPH_VISIBLE_LANE_LIMIT * COMMIT_GRAPH_LANE_WIDTH_PX}px` }">
          <GcTooltip v-slot="{ describedBy }" :text="COMMIT_GRAPH_OVERFLOW_COPY.lane(row.graph.lane)">
            <button type="button" tabindex="-1" data-graph-overflow-node :data-original-lane="row.graph.lane" :aria-label="COMMIT_GRAPH_OVERFLOW_COPY.lane(row.graph.lane)" :aria-describedby="describedBy"
              :style="{ width: `${COMMIT_GRAPH_LANE_WIDTH_PX}px`, height: `${COMMIT_ROW_HEIGHT_PX}px` }"
              @click="row.kind === 'commit' ? emit('select', row.commit.sha) : emit('inspectWorktree', row.worktree.path)"><span class="sr-only">◇</span></button>
          </GcTooltip>
        </div>
      </template>
    </div>
    <GcCommitHovercard v-if="commitCard !== null" :commit="commitCard.commit" :refs="refsBySha.get(commitCard.commit.sha) ?? []"
      :now="now" :anchor="commitCard.anchor" :issue-id="commitIssueId"
      @enter="cancelCommitClose" @leave="scheduleCommitClose" @dismiss="dismissCommit" @open-issue="openCommitIssue" />
  </div>
</template>
