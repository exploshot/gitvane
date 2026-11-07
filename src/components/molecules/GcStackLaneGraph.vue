<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, nextTick, ref, useId, watch } from 'vue'
import type { Stack, StackProviderProjection, StackUnimportableItem } from '@/types/generated/bindings'
import { computeStackLaneLayout, isUnimportableEdge, isUnimportableBranch, type StackLaneEdge, type StackLaneRow } from '@/composables/stackLaneLayout'
import { STACK_GRAPH, STACK_GRAPH_COPY, STACK_LANE_PALETTE } from '@/constants/stackGraph'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import type { GraphLayout, RoutedEdge } from '@/composables/multiplanGraphLayout'
import { MULTIPLAN_GRAPH_MARKER } from '@/constants/multiplanGraph'

const props = withDefaults(defineProps<{
  stack?: Stack
  spatial?: GraphLayout
  highlightedNodes?: ReadonlySet<string>
  canonicalStepOrder?: readonly string[]
  nativeChildByBranch?: Readonly<StackProviderProjection['nativeChildByBranch']>
  compact?: boolean
  nodeColors?: Readonly<Record<string, string>>
  selectedBranch?: string | null
  currentBranch?: string | null
  unimportableItems?: readonly StackUnimportableItem[]
  expandedBranches?: readonly string[]
  richRows?: boolean
  stateHeader?: string
  detailsHeader?: string
  showStep?: boolean
  showLegend?: boolean
  overview?: boolean
  forkTrunkChildren?: boolean
}>(), { highlightedNodes: () => new Set(), canonicalStepOrder: () => [], nativeChildByBranch: () => ({}), compact: false, nodeColors: () => ({}), selectedBranch: null, currentBranch: null, unimportableItems: () => [], expandedBranches: () => [], richRows: false, stateHeader: STACK_GRAPH_COPY.state, detailsHeader: STACK_GRAPH_COPY.details, showStep: true, showLegend: true, overview: false, forkTrunkChildren: false })
const emit = defineEmits<{ select: [branchName: string] }>()
const markerId = useId()
const collapsed = ref<Set<string>>(new Set())
const graph = ref<HTMLElement | null>(null)
const focusedBranch = ref<string | null>(null)
watch(() => props.stack?.id, () => {
  collapsed.value = new Set()
  focusedBranch.value = null
})
watch(() => props.selectedBranch, (branchName) => {
  focusedBranch.value = branchName
  if (branchName === null || props.stack === undefined) return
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
const layout = computed(() => {
  if (props.stack === undefined) throw new Error(STACK_GRAPH_COPY.missingBranch)
  return computeStackLaneLayout(props.stack, collapsed.value, props.unimportableItems, props.nativeChildByBranch, props.canonicalStepOrder, props.forkTrunkChildren)
})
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
const laneExtent = computed(() => STACK_GRAPH.inset * 2 + (layout.value.laneCount - 1) * STACK_GRAPH.laneWidth)
const width = computed(() => props.overview
  ? Math.max(STACK_GRAPH.overviewLaneWidth, laneExtent.value + STACK_GRAPH.overviewWidthPadding)
  : laneExtent.value)
const baseRowHeight = computed(() => props.overview ? STACK_GRAPH.overviewRowHeight : props.richRows ? STACK_GRAPH.richRowHeight : STACK_GRAPH.rowHeight)
const rowHeight = (branchName: string) => baseRowHeight.value + (props.expandedBranches.includes(branchName) ? STACK_GRAPH.expandedRowHeight : 0)
const height = computed(() => layout.value.rows.reduce((total, row) => total + rowHeight(row.branchName), 0))
const x = (lane: number) => STACK_GRAPH.inset + lane * STACK_GRAPH.laneWidth
const y = (row: number) => layout.value.rows.slice(0, row).reduce((total, item) => total + rowHeight(item.branchName), 0) + baseRowHeight.value / 2
const laneColor = (lane: number, branchName: string) => branchName === props.stack?.trunkBranch
  ? 'var(--gc-green)' : STACK_LANE_PALETTE[lane % STACK_LANE_PALETTE.length]
const spatialPath = (edge: RoutedEdge) => edge.points.map(([pointX, pointY], index) => `${index === 0 ? 'M' : 'L'} ${pointX} ${pointY}`).join(' ')
const highlightedEdge = (edge: RoutedEdge) => edge.kind !== 'relates' && props.highlightedNodes.has(edge.from) && props.highlightedNodes.has(edge.to)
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
  <section v-if="spatial" class="stack-lane-graph is-spatial" :style="{ width: `${spatial.width}px`, height: `${spatial.height}px` }">
    <svg class="stack-lane-graph__spatial-lanes" :width="spatial.width" :height="spatial.height" aria-hidden="true">
      <defs>
        <marker :id="`${markerId}-stack`" :viewBox="MULTIPLAN_GRAPH_MARKER.viewBox" :refX="MULTIPLAN_GRAPH_MARKER.refX" :refY="MULTIPLAN_GRAPH_MARKER.refY" :markerWidth="MULTIPLAN_GRAPH_MARKER.size" :markerHeight="MULTIPLAN_GRAPH_MARKER.size" orient="auto"><path :d="MULTIPLAN_GRAPH_MARKER.stackPath" fill="var(--gc-ac2)" /></marker>
        <marker :id="`${markerId}-production`" :viewBox="MULTIPLAN_GRAPH_MARKER.viewBox" :refX="MULTIPLAN_GRAPH_MARKER.refX" :refY="MULTIPLAN_GRAPH_MARKER.refY" :markerWidth="MULTIPLAN_GRAPH_MARKER.size" :markerHeight="MULTIPLAN_GRAPH_MARKER.size" orient="auto"><path :d="MULTIPLAN_GRAPH_MARKER.productionPath" fill="var(--gc-amber)" /></marker>
      </defs>
      <rect v-for="(band, index) in spatial.bands" :key="band.lane" :data-multiplan-lane="band.lane"
        :x="band.x" :y="band.y" :width="band.width" :height="band.height" :rx="MULTIPLAN_GRAPH_MARKER.bandRadius"
        class="stack-lane-graph__band" :style="{ '--band-color': STACK_LANE_PALETTE[index % STACK_LANE_PALETTE.length] }" />
      <path v-for="edge in spatial.edges" :key="edge.id" :data-multiplan-edge="edge.id" :data-edge-kind="edge.kind"
        :d="spatialPath(edge)" class="stack-lane-graph__edge stack-lane-graph__spatial-edge"
        :class="[`is-${edge.kind}`, { 'is-critical': edge.critical, 'is-highlighted': highlightedEdge(edge), 'is-dimmed': highlightedNodes.size > 0 && !highlightedEdge(edge) }]"
        :marker-end="edge.kind === 'relates' ? undefined : `url(#${markerId}-${edge.kind})`" />
    </svg>
    <div v-for="band in spatial.bands" :key="band.lane" class="stack-lane-graph__band-label" :style="{ left: `${band.x}px`, top: `${band.y}px` }"><slot name="lane-label" :lane-id="band.lane" /></div>
    <div v-for="(position, id) in spatial.nodes" :key="id" class="stack-lane-graph__spatial-node" :style="{ left: `${position.x}px`, top: `${position.y}px`, width: `${position.w}px`, height: `${position.h}px` }"><slot name="spatial-node" :id="String(id)" :position="position" /></div>
  </section>
  <section v-else-if="stack" ref="graph" role="treegrid" class="stack-lane-graph" :class="{ 'is-compact': compact, 'is-rich': richRows, 'is-step-hidden': !showStep, 'is-overview': overview }" :style="{ '--lane-width': `${width}px` }" :aria-label="STACK_GRAPH_COPY.label">
    <div v-if="overview" role="row" class="stack-lane-graph__header stack-lane-graph__overview-grid">
      <span role="columnheader">{{ STACK_GRAPH_COPY.graph }}</span>
      <span role="columnheader">{{ STACK_GRAPH_COPY.branch }}</span>
      <span role="columnheader">{{ STACK_GRAPH_COPY.state }}</span>
      <span role="columnheader">{{ STACK_GRAPH_COPY.pullRequest }}</span>
      <span role="columnheader">{{ STACK_GRAPH_COPY.parentBase }}</span>
      <span role="columnheader">{{ STACK_GRAPH_COPY.tip }}</span>
      <span role="columnheader">{{ STACK_GRAPH_COPY.aheadBehind }}</span>
    </div>
    <div v-else-if="!compact" role="row" class="stack-lane-graph__header" :style="{ '--lane-width': `${width}px` }">
      <span v-if="showStep" role="columnheader" class="stack-lane-graph__step">{{ STACK_GRAPH_COPY.step }}</span>
      <span role="columnheader" class="stack-lane-graph__branch">{{ STACK_GRAPH_COPY.branch }}</span>
      <span role="columnheader" class="stack-lane-graph__state">{{ stateHeader }}</span>
      <span v-if="$slots.details" role="columnheader" class="stack-lane-graph__details">{{ detailsHeader }}</span>
    </div>
    <div role="rowgroup" class="stack-lane-graph__body" :style="{ '--lane-width': `${width}px`, '--row-height': `${baseRowHeight}px` }">
      <svg class="stack-lane-graph__lanes" :width="width" :height="height" aria-hidden="true">
        <path v-for="edge in layout.edges" :key="`${edge.childBranch}:${edge.parentBranch}`"
          :data-stack-edge-child="edge.childBranch" :data-stack-edge-parent="edge.parentBranch" :d="path(edge)" class="stack-lane-graph__edge"
          :style="overview ? { '--edge-color': laneColor(edge.childLane, edge.childBranch) } : undefined"
          :class="{ 'is-secondary': !edge.primary, 'is-unimportable': isUnimportableEdge(edge.childBranch, edge.parentBranch, unimportableItems) }" />
        <circle v-for="row in layout.rows" :key="row.branchName"
          :cx="x(row.lane)" :cy="y(row.row)" :r="STACK_GRAPH.nodeRadius"
          :style="{ '--node-color': overview ? laneColor(row.lane, row.branchName) : nodeColors[row.branchName] }"
          class="stack-lane-graph__node" :class="{ 'is-selected': !overview && selectedBranch === row.branchName, 'is-current': overview && currentBranch === row.branchName, 'is-unimportable': isUnimportableBranch(row.branchName, stack, unimportableItems) }" />
      </svg>
      <div v-for="row in layout.rows" :key="row.branchName" class="stack-lane-graph__row"
        :class="{ 'is-expanded': expandedBranches.includes(row.branchName), 'is-rich': richRows, 'is-selected': selectedBranch === row.branchName, 'is-trunk': row.branchName === stack.trunkBranch, 'stack-lane-graph__overview-grid': overview }"
        :style="{ '--row-height': `${rowHeight(row.branchName)}px` }"
        :data-branch="row.branchName" role="row" :aria-level="row.level"
        :aria-selected="selectedBranch === row.branchName"
        :aria-expanded="row.descendantCount > 0 ? !row.collapsed : undefined"
        :tabindex="tabBranch === row.branchName ? 0 : -1"
        @focus="focusedBranch = row.branchName" @keydown="onKeydown($event, row)">
        <span v-if="overview" role="gridcell" class="stack-lane-graph__graph-cell" />
        <span v-if="showStep && !overview" role="gridcell" class="stack-lane-graph__step">{{ row.step }}</span>
        <div role="gridcell" class="stack-lane-graph__branch">
          <GcButton unstyled v-if="row.descendantCount > 0 && !overview" class="stack-lane-graph__toggle" type="button" tabindex="-1"
            :aria-label="row.collapsed ? STACK_GRAPH_COPY.expand : STACK_GRAPH_COPY.collapse"
            :aria-expanded="!row.collapsed" @click="toggle(row.branchName)">{{ row.collapsed ? '▸' : '▾' }}</GcButton>
          <GcButton unstyled class="stack-lane-graph__name truncate" type="button" tabindex="-1" :aria-pressed="selectedBranch === row.branchName" :aria-label="row.branchName" :title="row.branchName" @click="focusBranch(row.branchName); emit('select', row.branchName)">
            <GcRefChip v-if="overview" :label="row.branchName" :tone="row.branchName === stack.trunkBranch ? 'trunk' : currentBranch === row.branchName ? 'head' : 'remote'" />
            <template v-else>{{ row.branchName }}</template>
          </GcButton>
          <span v-if="row.collapsed" class="stack-lane-graph__folded">+{{ row.descendantCount }} {{ STACK_GRAPH_COPY.folded }}</span>
        </div>
        <div v-if="!compact || $slots.state" role="gridcell" class="stack-lane-graph__state"><slot name="state" :row="row"><span v-if="row.branchName === stack.trunkBranch">{{ STACK_GRAPH_COPY.trunk }}</span></slot></div>
        <template v-if="overview">
          <div role="gridcell" class="stack-lane-graph__pr"><slot name="pull-request" :row="row" /></div>
          <div role="gridcell" class="stack-lane-graph__parent"><slot name="parent-base" :row="row" /></div>
          <div role="gridcell" class="stack-lane-graph__tip"><slot name="tip" :row="row" /></div>
          <div role="gridcell" class="stack-lane-graph__ahead"><slot name="ahead-behind" :row="row" /></div>
          <details v-if="$slots.details && row.node !== null" class="stack-lane-graph__actions"><summary :aria-label="STACK_GRAPH_COPY.actions">{{ STACK_GRAPH_COPY.actionsGlyph }}</summary><slot name="details" :row="row" /></details>
        </template>
        <div v-else-if="$slots.details" role="gridcell" class="stack-lane-graph__details"><slot name="details" :row="row" /></div>
      </div>
    </div>
    <p v-if="!compact && showLegend" class="stack-lane-graph__legend">{{ STACK_GRAPH_COPY.legend }}</p>
  </section>
</template>

<style scoped>
.stack-lane-graph { min-width: 0; overflow: auto; }
.stack-lane-graph.is-spatial { position: relative; overflow: visible; }
.stack-lane-graph__spatial-lanes { position: absolute; inset: 0; pointer-events: none; }
.stack-lane-graph__band { fill: color-mix(in srgb, var(--band-color) var(--gc-multiplan-band-fill-mix), var(--gc-panel)); stroke: color-mix(in srgb, var(--band-color) var(--gc-multiplan-band-stroke-mix), var(--gc-bd)); }
.stack-lane-graph__band-label { position: absolute; padding: var(--gc-size-10) var(--gc-size-12); font-size: var(--gc-size-11); color: var(--gc-tx2); }
.stack-lane-graph__spatial-node { position: absolute; }
.stack-lane-graph__spatial-edge.is-production { stroke: var(--gc-amber); }
.stack-lane-graph__spatial-edge.is-relates { stroke: var(--gc-tx3); stroke-width: var(--gc-multiplan-relates-width); stroke-dasharray: var(--gc-multiplan-relates-dash); }
.stack-lane-graph__spatial-edge.is-critical, .stack-lane-graph__spatial-edge.is-highlighted { stroke-width: var(--gc-multiplan-emphasis-width); }
.stack-lane-graph__spatial-edge.is-dimmed { opacity: var(--gc-multiplan-edge-dimmed-opacity); }
.stack-lane-graph__header { display: flex; align-items: center; gap: 8px; height: 28px; font-size: 10px; opacity: .6; border-bottom: 1px solid var(--gc-bd); }
.stack-lane-graph__body { position: relative; }
.stack-lane-graph__lanes { position: absolute; left: 28px; top: 0; pointer-events: none; }
.stack-lane-graph.is-step-hidden .stack-lane-graph__lanes { left: var(--gc-size-8); }
.stack-lane-graph__edge { fill: none; stroke: var(--gc-ac2); stroke-width: 2; }
.stack-lane-graph.is-overview .stack-lane-graph__edge { stroke: var(--edge-color); }
.stack-lane-graph__edge.is-secondary { stroke: var(--gc-teal); stroke-dasharray: 4 3; }
.stack-lane-graph__edge.is-unimportable { stroke: var(--gc-red); stroke-dasharray: 4 3; }
.stack-lane-graph__node { fill: var(--gc-panel); stroke: var(--node-color, var(--gc-ac2)); stroke-width: 2; }
.stack-lane-graph__node.is-selected { fill: var(--node-color, var(--gc-ac2)); }
.stack-lane-graph.is-overview .stack-lane-graph__node.is-selected { fill: var(--node-color); }
.stack-lane-graph.is-overview .stack-lane-graph__node.is-current { fill: var(--node-color); }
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
.stack-lane-graph__name { font-family: monospace; text-align: left; }
.stack-lane-graph__toggle { width: 12px; flex-shrink: 0; opacity: .65; }
.stack-lane-graph__folded { opacity: .65; white-space: nowrap; font-size: 10px; }
.stack-lane-graph__state { flex: 1; min-width: 0; }
.stack-lane-graph__details { flex: 1; min-width: 0; overflow: hidden; }
.stack-lane-graph__legend { margin: 8px 10px; font-size: 10px; opacity: .6; }
.stack-lane-graph.is-overview { overflow: auto; }
.stack-lane-graph__overview-grid { display: grid; grid-template-columns: var(--lane-width) minmax(var(--gc-size-260), 1fr) var(--gc-size-158) var(--gc-size-125) var(--gc-size-182) var(--gc-size-75) var(--gc-size-66); gap: 0; min-width: max(var(--gc-size-850), calc(var(--gc-size-850) - var(--gc-size-116) + var(--lane-width))); }
.stack-lane-graph.is-overview .stack-lane-graph__header { height: var(--gc-size-30); background: var(--gc-elev); text-transform: uppercase; letter-spacing: var(--gc-column-tracking); opacity: 1; }
.stack-lane-graph.is-overview .stack-lane-graph__header > span { padding-left: var(--gc-size-8); }
.stack-lane-graph.is-overview .stack-lane-graph__header > span:first-child { text-align: center; padding-left: 0; }
.stack-lane-graph.is-overview .stack-lane-graph__lanes { left: 0; z-index: 1; }
.stack-lane-graph.is-overview .stack-lane-graph__row { position: relative; height: var(--row-height); border-bottom-color: var(--gc-bd2); }
.stack-lane-graph.is-overview .stack-lane-graph__row.is-selected { background: var(--gc-branch-current); }
.stack-lane-graph.is-overview .stack-lane-graph__row.is-trunk { background: var(--gc-elev); }
.stack-lane-graph.is-overview .stack-lane-graph__row > [role='gridcell'] { min-width: 0; padding: 0 var(--gc-size-8); }
.stack-lane-graph.is-overview .stack-lane-graph__branch { display: block; }
.stack-lane-graph.is-overview .stack-lane-graph__name { max-width: 100%; }
.stack-lane-graph.is-overview .stack-lane-graph__state, .stack-lane-graph.is-overview .stack-lane-graph__details { flex: none; }
.stack-lane-graph__pr, .stack-lane-graph__parent, .stack-lane-graph__tip, .stack-lane-graph__ahead { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.stack-lane-graph__parent, .stack-lane-graph__tip, .stack-lane-graph__ahead { font-family: var(--gc-font-mono); font-size: var(--gc-size-10_5); color: var(--gc-tx3); }
.stack-lane-graph__actions { position: absolute; right: var(--gc-size-8); top: var(--gc-size-8); z-index: 3; }
.stack-lane-graph__actions summary { cursor: pointer; color: var(--gc-tx3); opacity: 0; }
.stack-lane-graph__row:hover .stack-lane-graph__actions summary, .stack-lane-graph__actions:focus-within summary, .stack-lane-graph__actions[open] summary { opacity: 1; }
.stack-lane-graph__actions[open] { width: min(var(--gc-size-392), 90%); padding: var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); box-shadow: var(--gc-island-shadow); }
</style>
