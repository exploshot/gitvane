<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcMultiplanGraphNode from '@/components/molecules/GcMultiplanGraphNode.vue'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import { positionMultiplanGraph, multiplanBlockingChain, multiplanKeyboardTarget, multiplanLayoutSignature, type GraphLayout } from '@/composables/multiplanGraphLayout'
import { MULTIPLAN_GRAPH, MULTIPLAN_GRAPH_COPY } from '@/constants/multiplanGraph'
import type { MultiplanGraphSnapshot, MultiplanPr, MultiplanQuestion } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  graph: MultiplanGraphSnapshot
  selectedKey?: string | null
  questions?: MultiplanQuestion[]
}>(), { selectedKey: null, questions: () => [] })

const emit = defineEmits<{
  'select-pr': [prId: string]
  'invalid-graph': [message: string]
}>()

const viewport = ref<HTMLElement | null>(null)
const geometry = ref<GraphLayout | null>(null)
const invalid = ref(false)
const focusedId = ref<string | null>(null)
const hoveredId = ref<string | null>(null)
const scale = ref<number>(MULTIPLAN_GRAPH.initialScale)
const offset = ref({ x: 0, y: 0 })
const drag = ref<{ pointerId: number; clientX: number; clientY: number; x: number; y: number } | null>(null)
const viewportHeight = ref<number>(MULTIPLAN_GRAPH.minHeight)
let resizeObserver: ResizeObserver | null = null

const prs = computed(() => new Map(props.graph.nodes.map((pr) => [pr.id, pr])))
const lanes = computed(() => new Map(props.graph.lanes.map((lane) => [lane.id, lane.label])))
const highlighted = computed(() => geometry.value === null ? new Set<string>() : multiplanBlockingChain(props.graph, hoveredId.value ?? focusedId.value))
const tabId = computed(() => {
  for (const id of [focusedId.value, props.selectedKey]) {
    if (id !== null && prs.value.has(id)) return id
  }
  return props.graph.nodes[0]?.id ?? null
})
const questionCounts = computed(() => {
  const counts = new Map(props.graph.nodes.map((pr) => [pr.id, 0]))
  for (const question of props.questions) {
    if (question.state !== 'open' || question.prId === null) continue
    const count = counts.get(question.prId)
    if (count !== undefined) counts.set(question.prId, count + 1)
  }
  return counts
})
const cycleEdges = computed(() => {
  const edgeIds = new Set(props.graph.blockingCycle?.edgeIds)
  return props.graph.blockingEdges.filter((edge) => edgeIds.has(edge.id))
})

function prFor(id: string): MultiplanPr {
  const pr = prs.value.get(id)
  if (pr === undefined) throw new Error(MULTIPLAN_GRAPH_COPY.invalidGraph)
  return pr
}

function laneLabel(id: string): string {
  const label = lanes.value.get(id)
  if (label === undefined) throw new Error(MULTIPLAN_GRAPH_COPY.invalidGraph)
  return label
}

function questionsFor(id: string): number {
  const count = questionCounts.value.get(id)
  if (count === undefined) throw new Error(MULTIPLAN_GRAPH_COPY.invalidGraph)
  return count
}

function fit(): void {
  const layout = geometry.value
  const canvas = viewport.value
  if (layout === null || canvas === null) return
  const width = canvas.clientWidth
  if (width <= 0) return
  scale.value = Math.max(MULTIPLAN_GRAPH.minScale, Math.min(MULTIPLAN_GRAPH.initialScale, (width - MULTIPLAN_GRAPH.viewportPadding) / layout.width))
  offset.value = { x: Math.max(0, (width - layout.width * scale.value) * MULTIPLAN_GRAPH.centerRatio), y: 0 }
  viewportHeight.value = Math.min(layout.height * scale.value, window.innerHeight * MULTIPLAN_GRAPH.maxHeightViewportRatio)
}

function zoom(delta: number, point?: { x: number; y: number }): void {
  const canvas = viewport.value
  if (canvas === null) return
  const center = point ?? { x: canvas.clientWidth * MULTIPLAN_GRAPH.centerRatio, y: canvas.clientHeight * MULTIPLAN_GRAPH.centerRatio }
  const next = Math.max(MULTIPLAN_GRAPH.minScale, Math.min(MULTIPLAN_GRAPH.maxScale, scale.value + delta))
  const ratio = next / scale.value
  offset.value = { x: center.x - (center.x - offset.value.x) * ratio, y: center.y - (center.y - offset.value.y) * ratio }
  scale.value = next
}

function wheel(event: WheelEvent): void {
  if (!event.ctrlKey || viewport.value === null) return
  event.preventDefault()
  const bounds = viewport.value.getBoundingClientRect()
  zoom(-event.deltaY * MULTIPLAN_GRAPH.wheelZoomFactor, { x: event.clientX - bounds.left, y: event.clientY - bounds.top })
}

function startPan(event: PointerEvent): void {
  if (event.button !== MULTIPLAN_GRAPH.primaryPointerButton || !(event.target instanceof Element)
    || event.target.closest('[data-multiplan-pr]') !== null || viewport.value === null) return
  drag.value = { pointerId: event.pointerId, clientX: event.clientX, clientY: event.clientY, x: offset.value.x, y: offset.value.y }
  viewport.value.setPointerCapture(event.pointerId)
}

function pan(event: PointerEvent): void {
  const current = drag.value
  if (current === null || current.pointerId !== event.pointerId) return
  offset.value = { x: current.x + event.clientX - current.clientX, y: current.y + event.clientY - current.clientY }
}

function endPan(event: PointerEvent): void {
  if (drag.value?.pointerId !== event.pointerId) return
  drag.value = null
  if (viewport.value?.hasPointerCapture(event.pointerId)) viewport.value.releasePointerCapture(event.pointerId)
}

async function navigate(event: KeyboardEvent, id: string): Promise<void> {
  const layout = geometry.value
  if (layout === null || !['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'Enter', 'Tab'].includes(event.key)) return
  if (event.key === 'Tab' && (event.altKey || event.ctrlKey || event.metaKey)) return
  if (event.key === 'Enter') {
    event.preventDefault()
    emit('select-pr', id)
    return
  }
  let next: string | null | undefined
  if (event.key === 'Tab') {
    const index = props.graph.nodes.findIndex((node) => node.id === id)
    if (index < 0) throw new Error(MULTIPLAN_GRAPH_COPY.invalidGraph)
    next = props.graph.nodes[index + (event.shiftKey ? -1 : 1)]?.id
  } else {
    event.preventDefault()
    next = event.key === 'Home' ? props.graph.nodes[0]?.id : event.key === 'End' ? props.graph.nodes.at(-1)?.id : multiplanKeyboardTarget(props.graph, layout, id, event.key)
  }
  if (next === null || next === undefined) return
  event.preventDefault()
  focusedId.value = next
  await nextTick()
  const nodes = viewport.value?.querySelectorAll<HTMLButtonElement>('[data-multiplan-pr]')
  const target = Array.from(nodes ?? []).find((node) => node.dataset.multiplanPr === next)
  target?.focus({ preventScroll: true })
  const position = layout.nodes[next]
  if (position === undefined || viewport.value === null) return
  const left = position.x * scale.value + offset.value.x
  const top = position.y * scale.value + offset.value.y
  const right = left + position.w * scale.value
  const bottom = top + position.h * scale.value
  offset.value = {
    x: offset.value.x + (left < 0 ? -left : right > viewport.value.clientWidth ? viewport.value.clientWidth - right : 0),
    y: offset.value.y + (top < 0 ? -top : bottom > viewport.value.clientHeight ? viewport.value.clientHeight - bottom : 0),
  }
}

function leaveFocus(event: FocusEvent): void {
  if (!(event.relatedTarget instanceof Node) || !viewport.value?.contains(event.relatedTarget)) focusedId.value = null
}

watch(() => props.graph, async (graph) => {
  const previous = geometry.value === null ? null : multiplanLayoutSignature(geometry.value)
  hoveredId.value = null
  invalid.value = false
  try {
    geometry.value = positionMultiplanGraph(graph)
  } catch (error) {
    geometry.value = null
    invalid.value = true
    emit('invalid-graph', error instanceof Error ? error.message : MULTIPLAN_GRAPH_COPY.invalidGraph)
  }
  if (geometry.value !== null && multiplanLayoutSignature(geometry.value) === previous) {
    if (focusedId.value !== null && !graph.nodes.some((node) => node.id === focusedId.value)) focusedId.value = null
    return
  }
  focusedId.value = null
  await nextTick()
  fit()
}, { immediate: true })

onMounted(() => {
  if (viewport.value !== null) {
    resizeObserver = new ResizeObserver(fit)
    resizeObserver.observe(viewport.value)
  }
  fit()
})
onBeforeUnmount(() => resizeObserver?.disconnect())
</script>

<template>
  <section class="multiplan-graph" :aria-label="MULTIPLAN_GRAPH_COPY.label">
    <div class="multiplan-graph__toolbar">
      <span class="multiplan-graph__legend"><span class="stack">{{ MULTIPLAN_GRAPH_COPY.stack }}</span><span class="production">{{ MULTIPLAN_GRAPH_COPY.production }}</span><span class="relates">{{ MULTIPLAN_GRAPH_COPY.relates }}</span></span>
      <span v-if="graph.criticalPath" class="multiplan-graph__critical">{{ MULTIPLAN_GRAPH_COPY.criticalPath }} · {{ MULTIPLAN_GRAPH_COPY.minutes(graph.criticalPath.minutes) }}<span v-if="graph.criticalPath.unknownMinutePrIds.length"> · {{ MULTIPLAN_GRAPH_COPY.unknownMinutes(graph.criticalPath.unknownMinutePrIds.length) }}</span></span>
      <span class="multiplan-graph__controls"><GcButton size="compact" :aria-label="MULTIPLAN_GRAPH_COPY.zoomOut" :disabled="geometry === null || scale <= MULTIPLAN_GRAPH.minScale" @click="zoom(-MULTIPLAN_GRAPH.zoomStep)">{{ MULTIPLAN_GRAPH_COPY.minus }}</GcButton><output>{{ MULTIPLAN_GRAPH_COPY.zoom(scale) }}</output><GcButton size="compact" :aria-label="MULTIPLAN_GRAPH_COPY.zoomIn" :disabled="geometry === null || scale >= MULTIPLAN_GRAPH.maxScale" @click="zoom(MULTIPLAN_GRAPH.zoomStep)">{{ MULTIPLAN_GRAPH_COPY.plus }}</GcButton><GcButton size="compact" :disabled="geometry === null" @click="fit">{{ MULTIPLAN_GRAPH_COPY.fit }}</GcButton></span>
    </div>
    <div v-if="graph.blockingCycle && !invalid" class="multiplan-graph__cycle" :aria-label="MULTIPLAN_GRAPH_COPY.cycle">
      <strong>{{ MULTIPLAN_GRAPH_COPY.cycle }}</strong>
      <ul><li v-for="edge in cycleEdges" :key="edge.id" :data-cycle-edge="edge.id"><GcButton size="compact" @click="emit('select-pr', edge.fromPrId)">{{ prFor(edge.fromPrId).key }}</GcButton><span>{{ MULTIPLAN_GRAPH_COPY.arrow }}</span><GcButton size="compact" @click="emit('select-pr', edge.toPrId)">{{ prFor(edge.toPrId).key }}</GcButton></li></ul>
    </div>
    <p v-else-if="graph.nodes.length === 0" class="multiplan-graph__empty">{{ MULTIPLAN_GRAPH_COPY.empty }}</p>
    <div v-show="geometry !== null && graph.nodes.length > 0" ref="viewport" class="multiplan-graph__viewport" :class="{ 'is-panning': drag !== null }" :style="{ height: `${viewportHeight}px`, maxHeight: `${MULTIPLAN_GRAPH.maxHeightViewportRatio * MULTIPLAN_GRAPH.percentage}vh` }"
      @wheel="wheel" @pointerdown="startPan" @pointermove="pan" @pointerup="endPan" @pointercancel="endPan" @lostpointercapture="drag = null" @focusout="leaveFocus">
      <div class="multiplan-graph__transform" :style="{ transform: `translate(${offset.x}px, ${offset.y}px) scale(${scale})` }">
        <GcStackLaneGraph v-if="geometry" :spatial="geometry" :highlighted-nodes="highlighted">
          <template #lane-label="{ laneId }">{{ laneLabel(laneId) }}</template>
          <template #spatial-node="{ id }"><GcMultiplanGraphNode :pr="prFor(id)" :selected="selectedKey === id" :highlighted="highlighted.has(id)" :dimmed="highlighted.size > 0 && !highlighted.has(id)" :question-count="questionsFor(id)" :tabindex="tabId === id ? 0 : -1" @select="emit('select-pr', $event)" @focus="focusedId = $event" @hover="hoveredId = $event" @navigate="navigate" /></template>
        </GcStackLaneGraph>
      </div>
    </div>
  </section>
</template>

<style scoped>
.multiplan-graph { min-width: 0; max-width: 100%; overflow: hidden; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); }
.multiplan-graph__toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-12); padding: var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); font-size: var(--gc-size-11); }
.multiplan-graph__legend, .multiplan-graph__controls { display: flex; align-items: center; gap: var(--gc-size-8); }
.multiplan-graph__legend .stack { color: var(--gc-ac2); }
.multiplan-graph__legend .production { color: var(--gc-amber); }
.multiplan-graph__legend .relates { color: var(--gc-tx3); }
.multiplan-graph__critical { color: var(--gc-tx2); }
.multiplan-graph__controls { margin-left: auto; }
.multiplan-graph__controls output { min-width: var(--gc-size-40); text-align: center; }
.multiplan-graph__viewport { position: relative; overflow: hidden; width: 100%; cursor: grab; touch-action: none; }
.multiplan-graph__viewport.is-panning { cursor: grabbing; }
.multiplan-graph__transform { position: absolute; transform-origin: top left; }
.multiplan-graph__empty, .multiplan-graph__cycle { padding: var(--gc-size-16); color: var(--gc-tx2); }
.multiplan-graph__cycle ul { display: flex; flex-wrap: wrap; gap: var(--gc-size-8); padding-top: var(--gc-size-8); }
.multiplan-graph__cycle li { display: flex; align-items: center; gap: var(--gc-size-5); border-bottom: var(--gc-size-1) solid var(--gc-amber); }
</style>
