<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { Stack } from '@/types/generated/bindings'
import { computeStackLaneLayout, type StackLaneEdge } from '@/composables/stackLaneLayout'
import { STACK_GRAPH, STACK_GRAPH_COPY } from '@/constants/stackGraph'

const props = withDefaults(defineProps<{
  stack: Stack
  compact?: boolean
  nodeColors?: Readonly<Record<string, string>>
  selectedBranch?: string | null
  unimportableBranches?: readonly string[]
}>(), { compact: false, nodeColors: () => ({}), selectedBranch: null, unimportableBranches: () => [] })
const emit = defineEmits<{ select: [branchName: string] }>()
const collapsed = ref<Set<string>>(new Set())
watch(() => props.stack.id, () => { collapsed.value = new Set() })
watch(() => props.selectedBranch, (branchName) => {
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
const layout = computed(() => computeStackLaneLayout(props.stack, collapsed.value))
const width = computed(() => STACK_GRAPH.inset * 2 + (layout.value.laneCount - 1) * STACK_GRAPH.laneWidth)
const height = computed(() => layout.value.rows.length * STACK_GRAPH.rowHeight)
const x = (lane: number) => STACK_GRAPH.inset + lane * STACK_GRAPH.laneWidth
const y = (row: number) => row * STACK_GRAPH.rowHeight + STACK_GRAPH.rowHeight / 2
function path(edge: StackLaneEdge): string {
  const childX = x(edge.childLane)
  const childY = y(edge.childRow)
  const parentX = x(edge.parentLane)
  const parentY = y(edge.parentRow)
  return edge.primary
    ? `M ${childX} ${childY} V ${parentY - STACK_GRAPH.rowHeight / 2} Q ${childX} ${parentY} ${parentX} ${parentY}`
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
}
</script>

<template>
  <section class="stack-lane-graph" :class="{ 'is-compact': compact }" :aria-label="STACK_GRAPH_COPY.label">
    <div v-if="!compact" class="stack-lane-graph__header" :style="{ '--lane-width': `${width}px` }">
      <span class="stack-lane-graph__step">{{ STACK_GRAPH_COPY.step }}</span>
      <span class="stack-lane-graph__branch">{{ STACK_GRAPH_COPY.branch }}</span>
      <span class="stack-lane-graph__state">{{ STACK_GRAPH_COPY.state }}</span>
      <span v-if="$slots.details" class="stack-lane-graph__details">{{ STACK_GRAPH_COPY.details }}</span>
    </div>
    <div class="stack-lane-graph__body" :style="{ '--lane-width': `${width}px`, '--row-height': `${STACK_GRAPH.rowHeight}px` }">
      <svg class="stack-lane-graph__lanes" :width="width" :height="height" aria-hidden="true">
        <path v-for="edge in layout.edges" :key="`${edge.childBranch}:${edge.parentBranch}`"
          :d="path(edge)" class="stack-lane-graph__edge"
          :class="{ 'is-secondary': !edge.primary, 'is-unimportable': unimportableBranches.includes(edge.childBranch) }" />
        <circle v-for="row in layout.rows" :key="row.branchName"
          :cx="x(row.lane)" :cy="y(row.row)" :r="STACK_GRAPH.nodeRadius"
          :style="{ '--node-color': nodeColors[row.branchName] }"
          class="stack-lane-graph__node" :class="{ 'is-selected': selectedBranch === row.branchName, 'is-unimportable': unimportableBranches.includes(row.branchName) }" />
      </svg>
      <div v-for="row in layout.rows" :key="row.branchName" class="stack-lane-graph__row"
        :class="{ 'is-selected': selectedBranch === row.branchName, 'is-trunk': row.node === null }"
        :data-branch="row.branchName">
        <span class="stack-lane-graph__step">{{ row.step }}</span>
        <div class="stack-lane-graph__branch">
          <button v-if="row.descendantCount > 0" class="stack-lane-graph__toggle" type="button"
            :aria-label="row.collapsed ? STACK_GRAPH_COPY.expand : STACK_GRAPH_COPY.collapse"
            :aria-expanded="!row.collapsed" @click="toggle(row.branchName)">{{ row.collapsed ? '▸' : '▾' }}</button>
          <button class="stack-lane-graph__name" type="button" :aria-pressed="selectedBranch === row.branchName" :title="row.branchName" @click="emit('select', row.branchName)">{{ row.branchName }}</button>
          <span v-if="row.collapsed" class="stack-lane-graph__folded">+{{ row.descendantCount }} {{ STACK_GRAPH_COPY.folded }}</span>
        </div>
        <div v-if="!compact || $slots.state" class="stack-lane-graph__state"><slot name="state" :row="row"><span v-if="row.node === null">{{ STACK_GRAPH_COPY.trunk }}</span></slot></div>
        <div v-if="$slots.details" class="stack-lane-graph__details"><slot name="details" :row="row" /></div>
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
.stack-lane-graph__row.is-selected { background: var(--gc-acbg); }
.stack-lane-graph__step { width: 20px; flex-shrink: 0; text-align: center; opacity: .5; font-family: monospace; }
.stack-lane-graph__branch { display: flex; align-items: center; gap: 5px; padding-left: var(--lane-width); flex: 1; min-width: 0; }
.stack-lane-graph__name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: monospace; text-align: left; }
.stack-lane-graph__toggle { width: 12px; flex-shrink: 0; opacity: .65; }
.stack-lane-graph__folded { opacity: .65; white-space: nowrap; font-size: 10px; }
.stack-lane-graph__state { flex: 1; min-width: 0; }
.stack-lane-graph__details { flex: 1; min-width: 0; overflow: hidden; }
.stack-lane-graph__legend { margin: 8px 10px; font-size: 10px; opacity: .6; }
</style>
