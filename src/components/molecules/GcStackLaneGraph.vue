<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { Stack, StackProviderProjection, StackUnimportableItem } from '@/types/generated/bindings'
import { computeStackLaneLayout, isUnimportableEdge, isUnimportableBranch, type StackLaneEdge, type StackLaneRow } from '@/composables/stackLaneLayout'
import { STACK_GRAPH, STACK_GRAPH_COPY } from '@/constants/stackGraph'

const props = withDefaults(defineProps<{
  stack: Stack
  canonicalStepOrder?: readonly string[]
  nativeChildByBranch?: Readonly<StackProviderProjection['nativeChildByBranch']>
  compact?: boolean
  nodeColors?: Readonly<Record<string, string>>
  selectedBranch?: string | null
  unimportableItems?: readonly StackUnimportableItem[]
  expandedBranches?: readonly string[]
  richRows?: boolean
  detailsHeader?: string
}>(), { canonicalStepOrder: () => [], nativeChildByBranch: () => ({}), compact: false, nodeColors: () => ({}), selectedBranch: null, unimportableItems: () => [], expandedBranches: () => [], richRows: false, detailsHeader: STACK_GRAPH_COPY.details })
const emit = defineEmits<{ select: [branchName: string] }>()
const collapsed = ref<Set<string>>(new Set())
const graph = ref<HTMLElement | null>(null)
const focusedBranch = ref<string | null>(null)
watch(() => props.stack.id, () => {
  collapsed.value = new Set()
  focusedBranch.value = null
})
watch(() => props.selectedBranch, (branchName) => {
  focusedBranch.value = branchName
  if (branchName === null) return
  const next = new Set(collapsed.value)
  const visited = new Set<string>()
  let parent = props.stack.edges.find((edge) => edge.primary && edge.childBranch === branchName)?.parentBranch
  while (parent !== undefined && !visited.has(parent)) {
    visited.add(parent)
    next.delete(parent)
    parent = props.stack.edges.find((edge) => edge.primary && edge.childBranch === parent)?.parentBranch
  }
  collapsed.value = next
})
const layout = computed(() => computeStackLaneLayout(props.stack, collapsed.value, props.unimportableItems, props.nativeChildByBranch, props.canonicalStepOrder))
const tabBranch = computed(() => {
  const preferred = focusedBranch.value ?? props.selectedBranch
  return layout.value.rows.find((row) => row.branchName === preferred)?.branchName
    ?? layout.value.rows[0]?.branchName
})
async function focusBranch(branchName: string): Promise<void> {
  focusedBranch.value = branchName
  await nextTick()
  const rows = graph.value?.querySelectorAll<HTMLElement>('[data-branch]')
  const target = Array.from(rows ?? []).find((row) => row.dataset.branch === branchName)
  target?.focus()
}
function onKeydown(event: KeyboardEvent, row: StackLaneRow): void {
  if (event.target !== event.currentTarget) return
  let target: string | undefined
  switch (event.key) {
    case 'ArrowUp': target = layout.value.rows[row.row - 1]?.branchName; break
    case 'ArrowDown': target = layout.value.rows[row.row + 1]?.branchName; break
    case 'Home': target = layout.value.rows[0]?.branchName; break
    case 'End': target = layout.value.rows.at(-1)?.branchName; break
    case 'ArrowLeft':
      if (row.descendantCount > 0 && !row.collapsed) toggle(row.branchName)
      else target = layout.value.rows.find((candidate) => candidate.branchName === row.parentBranch)?.branchName
      break
    case 'ArrowRight':
      if (row.collapsed) toggle(row.branchName)
      else target = layout.value.rows.find((candidate) => candidate.parentBranch === row.branchName)?.branchName
      break
    case 'Enter':
    case ' ': emit('select', row.branchName); break
    default: return
  }
  event.preventDefault()
  void focusBranch(target ?? row.branchName)
}
const width = computed(() => STACK_GRAPH.inset * 2 + (layout.value.laneCount - 1) * STACK_GRAPH.laneWidth)
const baseRowHeight = computed(() => props.richRows ? STACK_GRAPH.richRowHeight : STACK_GRAPH.rowHeight)
const rowHeight = (branchName: string) => baseRowHeight.value + (props.expandedBranches.includes(branchName) ? STACK_GRAPH.expandedRowHeight : 0)
const height = computed(() => layout.value.rows.reduce((total, row) => total + rowHeight(row.branchName), 0))
const x = (lane: number) => STACK_GRAPH.inset + lane * STACK_GRAPH.laneWidth
const y = (row: number) => layout.value.rows.slice(0, row).reduce((total, item) => total + rowHeight(item.branchName), 0) + baseRowHeight.value / 2
function path(edge: StackLaneEdge): string {
  const childX = x(edge.childLane)
  const childY = y(edge.childRow)
  const parentX = x(edge.parentLane)
  const parentY = y(edge.parentRow)
  return edge.primary
    ? `M ${childX} ${childY} V ${parentY - baseRowHeight.value / 2} Q ${childX} ${parentY} ${parentX} ${parentY}`
    : `M ${childX} ${childY} H ${x(edge.lane)} V ${parentY} H ${parentX}`
}
function toggle(branchName: string): void {
  const next = new Set(collapsed.value)
  if (next.has(branchName)) next.delete(branchName)
  else {
    next.add(branchName)
    emit('select', branchName)
  }
  collapsed.value = next
  void focusBranch(branchName)
}
</script>

<template>
  <section ref="graph" role="treegrid" class="stack-lane-graph" :class="{ 'is-compact': compact, 'is-rich': richRows }" :aria-label="STACK_GRAPH_COPY.label">
    <div v-if="!compact" role="row" class="stack-lane-graph__header" :style="{ '--lane-width': `${width}px` }">
      <span role="columnheader" class="stack-lane-graph__step">{{ STACK_GRAPH_COPY.step }}</span>
      <span role="columnheader" class="stack-lane-graph__branch">{{ STACK_GRAPH_COPY.branch }}</span>
      <span role="columnheader" class="stack-lane-graph__state">{{ STACK_GRAPH_COPY.state }}</span>
      <span v-if="$slots.details" role="columnheader" class="stack-lane-graph__details">{{ detailsHeader }}</span>
    </div>
    <div role="rowgroup" class="stack-lane-graph__body" :style="{ '--lane-width': `${width}px`, '--row-height': `${STACK_GRAPH.rowHeight}px` }">
      <svg class="stack-lane-graph__lanes" :width="width" :height="height" aria-hidden="true">
        <path v-for="edge in layout.edges" :key="`${edge.childBranch}:${edge.parentBranch}`"
          :data-stack-edge-child="edge.childBranch" :data-stack-edge-parent="edge.parentBranch" :d="path(edge)" class="stack-lane-graph__edge"
          :class="{ 'is-secondary': !edge.primary, 'is-unimportable': isUnimportableEdge(edge.childBranch, edge.parentBranch, unimportableItems) }" />
        <circle v-for="row in layout.rows" :key="row.branchName"
          :cx="x(row.lane)" :cy="y(row.row)" :r="STACK_GRAPH.nodeRadius"
          :style="{ '--node-color': nodeColors[row.branchName] }"
          class="stack-lane-graph__node" :class="{ 'is-selected': selectedBranch === row.branchName, 'is-unimportable': isUnimportableBranch(row.branchName, stack, unimportableItems) }" />
      </svg>
      <div v-for="row in layout.rows" :key="row.branchName" class="stack-lane-graph__row"
        :class="{ 'is-expanded': expandedBranches.includes(row.branchName), 'is-rich': richRows, 'is-selected': selectedBranch === row.branchName, 'is-trunk': row.branchName === stack.trunkBranch }"
        :style="{ '--row-height': `${rowHeight(row.branchName)}px` }"
        :data-branch="row.branchName" role="row" :aria-level="row.level"
        :aria-selected="selectedBranch === row.branchName"
        :aria-expanded="row.descendantCount > 0 ? !row.collapsed : undefined"
        :tabindex="tabBranch === row.branchName ? 0 : -1"
        @focus="focusedBranch = row.branchName" @keydown="onKeydown($event, row)">
        <span role="gridcell" class="stack-lane-graph__step">{{ row.step }}</span>
        <div role="gridcell" class="stack-lane-graph__branch">
          <button v-if="row.descendantCount > 0" class="stack-lane-graph__toggle" type="button" tabindex="-1"
            :aria-label="row.collapsed ? STACK_GRAPH_COPY.expand : STACK_GRAPH_COPY.collapse"
            :aria-expanded="!row.collapsed" @click="toggle(row.branchName)">{{ row.collapsed ? '▸' : '▾' }}</button>
          <button class="stack-lane-graph__name" type="button" tabindex="-1" :aria-pressed="selectedBranch === row.branchName" :title="row.branchName" @click="focusBranch(row.branchName); emit('select', row.branchName)">{{ row.branchName }}</button>
          <span v-if="row.collapsed" class="stack-lane-graph__folded">+{{ row.descendantCount }} {{ STACK_GRAPH_COPY.folded }}</span>
        </div>
        <div v-if="!compact || $slots.state" role="gridcell" class="stack-lane-graph__state"><slot name="state" :row="row"><span v-if="row.branchName === stack.trunkBranch">{{ STACK_GRAPH_COPY.trunk }}</span></slot></div>
        <div v-if="$slots.details" role="gridcell" class="stack-lane-graph__details"><slot name="details" :row="row" /></div>
      </div>
    </div>
    <p v-if="!compact" class="stack-lane-graph__legend">{{ STACK_GRAPH_COPY.legend }}</p>
  </section>
</template>

<style scoped>
.stack-lane-graph { min-width: 0; overflow: auto; }
.stack-lane-graph__header { display: flex; align-items: center; gap: 8px; height: 28px; font-size: 10px; opacity: .6; border-bottom: 1px solid var(--gc-bd); }
.stack-lane-graph__body { position: relative; }
.stack-lane-graph__lanes { position: absolute; left: 28px; top: 0; pointer-events: none; }
.stack-lane-graph__edge { fill: none; stroke: var(--gc-ac2); stroke-width: 2; }
.stack-lane-graph__edge.is-secondary { stroke: var(--gc-teal); stroke-dasharray: 4 3; }
.stack-lane-graph__edge.is-unimportable { stroke: var(--gc-red); stroke-dasharray: 4 3; }
.stack-lane-graph__node { fill: var(--gc-panel); stroke: var(--node-color, var(--gc-ac2)); stroke-width: 2; }
.stack-lane-graph__node.is-selected { fill: var(--node-color, var(--gc-ac2)); }
.stack-lane-graph__node.is-unimportable { stroke: var(--gc-red); }
.stack-lane-graph__row { display: flex; align-items: center; height: var(--row-height); border-bottom: 1px solid var(--gc-bd); gap: 8px; font-size: 11px; }
.stack-lane-graph__row:focus-visible { outline: 2px solid var(--gc-ac2); outline-offset: -2px; }
.stack-lane-graph__row.is-selected { background: var(--gc-acbg); }
.stack-lane-graph__row.is-rich { align-items: flex-start; padding-top: var(--gc-size-8); }
.stack-lane-graph__row.is-expanded .stack-lane-graph__details { overflow: visible; }
.stack-lane-graph.is-rich .stack-lane-graph__branch { flex: 0 0 25%; }
.stack-lane-graph.is-rich .stack-lane-graph__state { flex: 0 0 18%; }
.stack-lane-graph.is-rich .stack-lane-graph__details { flex: 1; }
.stack-lane-graph__step { width: 20px; flex-shrink: 0; text-align: center; opacity: .5; font-family: monospace; }
.stack-lane-graph__branch { display: flex; align-items: center; gap: 5px; padding-left: var(--lane-width); flex: 1; min-width: 0; }
.stack-lane-graph__name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: monospace; text-align: left; }
.stack-lane-graph__toggle { width: 12px; flex-shrink: 0; opacity: .65; }
.stack-lane-graph__folded { opacity: .65; white-space: nowrap; font-size: 10px; }
.stack-lane-graph__state { flex: 1; min-width: 0; }
.stack-lane-graph__details { flex: 1; min-width: 0; overflow: hidden; }
.stack-lane-graph__legend { margin: 8px 10px; font-size: 10px; opacity: .6; }
</style>
