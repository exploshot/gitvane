<script setup lang="ts">
import { GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import { indexedGraphRows } from '@/composables/useIndexedGraphRows'
import { useGraphHover } from '@/composables/useGraphHover'
import { computed, nextTick, ref, toRef, watch } from 'vue'

import { useIndexedCommitReveal } from '@/composables/useIndexedCommitReveal'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import { INDEX_COPY } from '@/constants/indexedHistory'
import GcCommitGraphCanvas from '@/components/atoms/GcCommitGraphCanvas.vue'
import GcCommitGraphRow from '@/components/molecules/GcCommitGraphRow.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import { countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import { COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_GRAPH_RAIL_WIDTH_PX, renderedGraphLaneCount } from '@/constants/graph'
import type { GraphWorktree } from '@/composables/useGraphWorktrees'
import type { GraphRefRequest, GraphRefWorktree } from '@/composables/useGraphRefMenu'
import type { CommitActionRequest } from '@/constants/commitActions'
import type { GraphColumnWidths } from '@/constants/graphWorkspace'
import { useScrollbarWidth } from '@/composables/useScrollbarWidth'
import { useToastStore } from '@/stores/toasts'
import { useIndexedHistory, useIndexedScrollAnchor, logicalScroll, physicalScroll, INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT } from '@/composables/useIndexedHistory'
import type { BranchRef, CommitNode, GraphSeedFilter } from '@/types/generated/bindings'

const props = defineProps<{
  revealTarget?: GraphRevealTarget | null
  repositoryKey: string | null; contextKey: string; seedFilter: GraphSeedFilter | null
  commits: readonly CommitNode[]; refsBySha: ReadonlyMap<string, BranchRef[]>; selectedSha: string | null
  now: number; widths: GraphColumnWidths; worktrees: readonly GraphWorktree[]; selectedWorktree: string | null
  worktreeBranches: readonly GraphRefWorktree[]; refActionPending: boolean; refActionError: string | null; pinnedRef: string | null; pinnedSha: string | null
}>()
const emit = defineEmits<{ select: [sha: string]; hydrate: [node: CommitNode]; inspectWorktree: [path: string]; openWorktree: [request: { path: string; contextKey: string | null; repositoryKey: string | null }]; switchRef: [request: GraphRefRequest]; openRefWorktree: [request: GraphRefRequest]; commitAction: [request: CommitActionRequest]; scrollbarWidth: [width: number]; railWidth: [width: number] }>()
const indexContext = computed(() => JSON.stringify([props.contextKey, [...props.refsBySha].map(([sha, refs]) => [sha, refs.map(ref => [ref.fullName, ref.targetSha, ref.isHead])]), props.worktrees.map(tree => [tree.path, tree.headOid])]))
const history = useIndexedHistory(toRef(props, 'repositoryKey'), indexContext, toRef(props, 'seedFilter'))
const toasts = useToastStore()
watch(history.error, error => {
  const key = `history-index:${props.repositoryKey}`
  if (error !== null) toasts.show({ key, kind: 'error', message: error })
  else toasts.remove(key)
})
const container = ref<HTMLElement | null>(null)
const scroll = ref(0)
const viewport = ref(560)
const focused = ref(0)
const activeRefSha = ref<string | null>(null)
const count = computed(() => (history.totalCount.value ?? (history.indexedCount.value || props.commits.length)) + props.worktrees.length)
useIndexedScrollAnchor(count, viewport, scroll, container)
const track = computed(() => Math.min(count.value * INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT))
const logical = computed(() => logicalScroll(scroll.value, count.value, viewport.value))
const first = computed(() => Math.max(0, Math.floor(logical.value / INDEX_ROW_HEIGHT) - 8))
const visibleCount = computed(() => Math.ceil(viewport.value / INDEX_ROW_HEIGHT) + 18)
const rows = computed(() => Array.from({ length: Math.max(0, Math.min(visibleCount.value, count.value - first.value)) }, (_, offset) => {
  const index = first.value + offset
  const commitIndex = index - props.worktrees.length
  return {
    index, top: scroll.value + index * INDEX_ROW_HEIGHT - logical.value,
    worktree: index < props.worktrees.length ? props.worktrees[index] : undefined,
    node: commitIndex < 0 ? undefined : history.indexedCount.value === 0 ? props.commits[commitIndex] : history.nodes.value.get(commitIndex),
  }
}))
const hoverNodes = computed(() => rows.value.slice(0, GRAPH_HOVER_NODE_LIMIT).flatMap(row => row.worktree !== undefined ? [{ sha: `worktree:${row.worktree.path}`, parents: [row.worktree.headOid] }] : row.node === undefined ? [] : [row.node]))
const hover = useGraphHover(hoverNodes, computed(() => JSON.stringify([props.repositoryKey, props.contextKey])))
const graphRows = computed(() => {
  const entries = rows.value.flatMap(row => row.node === undefined ? [] : [[row.index - props.worktrees.length, row.node] as const])
  const heads = new Set(props.worktrees.map(tree => tree.headOid))
  if (heads.size > 0 && history.indexedCount.value > 0) {
    const included = new Set(entries.map(([index]) => index))
    let inspected = 0
    for (const [index, node] of history.nodes.value) {
      if (inspected >= GRAPH_HOVER_NODE_LIMIT) break
      inspected += 1
      if (heads.has(node.sha) && !included.has(index)) entries.push([index, node])
    }
    entries.sort(([left], [right]) => left - right)
  }
  return indexedGraphRows(entries, props.worktrees, props.pinnedSha)
})
const worktreeLaneStart = computed(() => graphRows.value.find(row => row.worktree)?.lane ?? 0)
const visibleGraphRows = computed(() => graphRows.value.filter(row => row.row >= first.value && row.row < first.value + visibleCount.value))
const laneCount = computed(() => Math.max(1, countCommitGraphLanes(graphRows.value)))
const railWidthPx = computed(() => Math.max(COMMIT_GRAPH_RAIL_WIDTH_PX, renderedGraphLaneCount(laneCount.value) * COMMIT_GRAPH_LANE_WIDTH_PX))
const widths = computed(() => ({ ...props.widths, graph: Math.max(props.widths.graph, railWidthPx.value) }))
let pendingKeyboardFocus = false
watch(history.nodes, async () => {
  if (!pendingKeyboardFocus) return
  await nextTick()
  if (document.activeElement !== document.body && container.value?.contains(document.activeElement) !== true) { pendingKeyboardFocus = false; return }
  container.value?.querySelector<HTMLElement>(`[data-index-row="${focused.value}"]`)?.focus()
  if (rows.value.some(row => row.index === focused.value && row.node !== undefined)) pendingKeyboardFocus = false
})
const scrollbar = useScrollbarWidth(container, element => { viewport.value = element.clientHeight || 560 })
watch(scrollbar, width => emit('scrollbarWidth', width), { immediate: true })
watch(railWidthPx, width => emit('railWidth', width), { immediate: true })
watch([first, visibleCount, () => history.indexedCount.value], () => history.request(Math.max(0, first.value - props.worktrees.length), visibleCount.value), { immediate: true })
watch(() => props.contextKey, () => { scroll.value = 0; focused.value = 0; if (container.value !== null) container.value.scrollTop = 0 })
const revealSha = computed(() => props.revealTarget?.kind === 'commit' ? props.revealTarget : null)
function revealRow(index: number): void {
  focused.value = index
  scroll.value = physicalScroll(Math.max(0, (index - 1) * INDEX_ROW_HEIGHT), count.value, viewport.value)
  if (container.value !== null) container.value.scrollTop = scroll.value
  history.request(Math.max(0, index - props.worktrees.length - 1), visibleCount.value)
}
let provisionalReveal: { target: GraphRevealTarget; context: string; repository: string | null } | null = null
watch([revealSha, () => props.commits, () => props.worktrees, history.indexedCount, container, () => props.contextKey, () => props.repositoryKey], ([target]) => {
  if (provisionalReveal !== null && (provisionalReveal.target !== target
    || provisionalReveal.context !== props.contextKey || provisionalReveal.repository !== props.repositoryKey)) provisionalReveal = null
  if (target === null || history.indexedCount.value !== 0 || container.value === null || provisionalReveal !== null) return
  const index = props.commits.findIndex(node => node.sha === target.sha)
  if (index < 0) return
  revealRow(index + props.worktrees.length)
  provisionalReveal = { target, context: props.contextKey, repository: props.repositoryKey }
}, { immediate: true })
useIndexedCommitReveal(toRef(props, 'repositoryKey'), history.snapshot, history.indexedCount, history.isComplete, revealSha,
  index => revealRow(index + props.worktrees.length), message => {
    const key = `history-reveal:${props.repositoryKey}`
    if (message === null) toasts.remove(key)
    else toasts.show({ key, kind: 'error', message })
  })
watch([() => props.revealTarget, () => props.worktrees, container], ([target, worktrees, element]) => {
  if (target?.kind !== 'worktree' || element === null) return
  const index = worktrees.findIndex(tree => tree.path === target.path)
  if (index >= 0) revealRow(index)
}, { immediate: true })
watch([history.nodes, revealSha], ([nodes, target]) => {
  if (target === null) return
  const node = [...nodes.values()].find(node => node.sha === target.sha)
  if (node !== undefined) emit('hydrate', node)
})
function select(node: CommitNode): void { emit('hydrate', node); emit('select', node.sha) }
function action(node: CommitNode, request: CommitActionRequest): void { emit('hydrate', node); emit('commitAction', request) }
function onFocus(event: FocusEvent): void {
  if (!(event.target instanceof Element)) return
  const attribute = event.target.closest('[data-index-row]')?.getAttribute('data-index-row')
  if (attribute === null || attribute === undefined) return
  const index = Number(attribute)
  if (Number.isSafeInteger(index) && index >= 0 && index < count.value) focused.value = index
}
async function keydown(event: KeyboardEvent): Promise<void> {
  if ((event.target as HTMLElement).closest('[role=menu],input,textarea,select') !== null) return
  let next = focused.value
  if (event.key === 'ArrowDown') next += 1
  else if (event.key === 'ArrowUp') next -= 1
  else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = count.value - 1
  else if (event.key === 'Enter') {
    const row = rows.value.find(row => row.index === focused.value)
    if (row?.node !== undefined) select(row.node)
    else if (row?.worktree !== undefined) emit('inspectWorktree', row.worktree.path)
    return
  } else return
  event.preventDefault()
  pendingKeyboardFocus = true
  focused.value = Math.max(0, Math.min(count.value - 1, next))
  const top = focused.value * INDEX_ROW_HEIGHT
  const target = top < logical.value ? top : top + INDEX_ROW_HEIGHT > logical.value + viewport.value ? top + INDEX_ROW_HEIGHT - viewport.value : logical.value
  scroll.value = physicalScroll(target, count.value, viewport.value)
  if (container.value !== null) container.value.scrollTop = scroll.value
  await nextTick()
  container.value?.querySelector<HTMLElement>(`[data-index-row="${focused.value}"]`)?.focus()
}
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col">
    <div ref="container" data-ui="indexed-history-scroll" class="relative min-h-0 flex-1 overflow-y-auto" tabindex="0" role="group" :aria-label="INDEX_COPY.history" @scroll="hover.leave(); scroll = ($event.target as HTMLElement).scrollTop" @keydown="keydown" @focusin="onFocus">
      <div class="relative" :style="{ height: `${track}px` }" data-ui="indexed-history-track">
        <GcCommitGraphCanvas :dim-unrelated="hover.dimUnrelated.value" :ancestry="hover.ancestry.value" class="absolute z-[1] pointer-events-none" :row-count="rows.length" :rows="visibleGraphRows" :edge-rows="graphRows" :row-offset="first" :row-height="INDEX_ROW_HEIGHT" :lane-count="laneCount" :style="{ top: `${scroll + first * INDEX_ROW_HEIGHT - logical}px`, left: `${widths.refs}px` }" />
        <template v-for="row in rows" :key="`${history.snapshot.value}:${row.index}`">
          <GcUncommittedRow :lane="worktreeLaneStart + row.index" v-if="row.worktree !== undefined" :path="row.worktree.path" :branch-name="row.worktree.branchName" :counts="row.worktree.counts" :pending="refActionPending" :change-count="row.worktree.changeCount" :current="row.worktree.isCurrent" :selected="selectedWorktree === row.worktree.path" :widths="widths" class="absolute inset-x-0" :data-index-row="row.index" :tabindex="focused === row.index ? 0 : -1" :style="{ top: `${row.top}px` }" @hover="$event ? hover.enter(`worktree:${row.worktree.path}`) : hover.leave()" :dimmed="hover.dimUnrelated.value && hover.ancestry.value !== null && !hover.ancestry.value.has(`worktree:${row.worktree.path}`)" :highlighted="hover.target.value === `worktree:${row.worktree.path}`" @open="emit('openWorktree', { path: row.worktree.path, repositoryKey, contextKey })" @select="emit('inspectWorktree', row.worktree.path)" />
          <GcCommitGraphRow v-else-if="row.node !== undefined" :commit="row.node" @hover="$event === null ? hover.leave() : hover.enter($event)" :dimmed="hover.dimUnrelated.value && hover.ancestry.value !== null && !hover.ancestry.value.has(row.node.sha)" :highlighted="hover.ancestry.value?.has(row.node.sha)" :refs="refsBySha.get(row.node.sha) ?? []" :selected="selectedWorktree === null && selectedSha === row.node.sha" :now="now" :widths="widths" :repository-key="repositoryKey" :context-key="contextKey" :worktree-paths="worktrees.filter(tree => tree.headOid === row.node?.sha).map(tree => tree.path)" :worktree-branches="worktreeBranches" :ref-action-pending="refActionPending" :ref-action-error="refActionError" :active-ref-sha="activeRefSha" :pinned-ref="pinnedRef" class="absolute inset-x-0" :data-index-row="row.index" :tabindex="focused === row.index ? 0 : -1" :style="{ top: `${row.top}px` }" @select="select(row.node)" @ref-menu-open="activeRefSha = $event" @switch-ref="emit('switchRef', $event)" @open-ref-worktree="emit('openRefWorktree', $event)" @commit-action="action(row.node, $event)" />
          <div v-else class="absolute inset-x-0 border-b border-bd px-gc-14 text-gc-12 text-tx3" :data-index-row="row.index" :tabindex="focused === row.index ? 0 : -1" :style="{ top: `${row.top}px`, height: `${INDEX_ROW_HEIGHT}px` }" :aria-label="INDEX_COPY.loadingCommit">{{ INDEX_COPY.loadingCommit }} {{ row.index - worktrees.length + 1 }}…</div>
        </template>
      </div>
    </div>
  </div>
</template>
