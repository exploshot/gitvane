<script setup lang="ts">
import GcBareButton from '@/components/atoms/GcBareButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import GcCanvasHost from '@/components/organisms/GcCanvasHost.vue'
import GcCanvasControls from '@/components/molecules/GcCanvasControls.vue'
import GcCanvasMinimap from '@/components/molecules/GcCanvasMinimap.vue'
import GcCanvasNodeCard from '@/components/molecules/GcCanvasNodeCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcCanvasEdgePath from '@/components/atoms/GcCanvasEdgePath.vue'
import GcCanvasEdgeLabel from '@/components/atoms/GcCanvasEdgeLabel.vue'
import GcCanvasPort from '@/components/atoms/GcCanvasPort.vue'
import { useCanvasViewport } from '@/composables/useCanvasViewport'
import GcButton from '@/components/atoms/GcButton.vue'
import { FLOW_CANVAS, FLOW_COPY, FLOW_GROUPS, FLOW_NODE_TYPES, flowEdgeLabel } from '@/constants/flows'
import type { NodeCanvasGraph, NodeCanvasNode } from '@/types/nodeCanvas'
import { flowRoutePath, routeFlow } from '@/composables/flowLayout'

const props = defineProps<{
  graph: NodeCanvasGraph
  mode: 'edit' | 'view'
  selectedId: string | null
}>()

const emit = defineEmits<{
  select: [id: string | null]
  focus: [id: string]
  selection: [ids: string[]]
  move: [ids: string[], dx: number, dy: number]
  connect: [from: string, port: string, to: string]
  deleteEdge: [id: string]
  deleteNodes: [ids: string[]]
  insert: [type: string, x: number, y: number, from: string | null, port: string | null]
  copy: [ids: string[]]
  paste: []
  duplicate: [ids: string[]]
  undo: []
  redo: []
  layout: []
  approve: [id: string]
  reject: [id: string]
}>()

const canvasHost = ref<InstanceType<typeof GcCanvasHost> | null>(null)
const creatorSearch = ref<InstanceType<typeof GcTextInput> | null>(null)
const selectedIds = ref<string[]>([])
const selectedEdge = ref<string | null>(null)
const hoveredEdge = ref<string | null>(null)
const creatorOpen = ref(false)
const creatorQuery = ref('')
const creatorSource = ref<{ from: string; port: string } | null>(null)
const wire = ref<{ from: string; port: string; x: number; y: number } | null>(null)
const box = ref<{ x: number; y: number; width: number; height: number } | null>(null)
const previews = ref<Record<string, { x: number; y: number }>>({})
let gesture: {
  kind: 'node' | 'box'
  x: number
  y: number
  ids: string[]
  positions: Record<string, { x: number; y: number }>
} | null = null

watch(() => props.selectedId, id => {
  if (id !== null && selectedIds.value.includes(id)) return
  selectedIds.value = id === null ? [] : [id]
  selectedEdge.value = null
}, { immediate: true })

const nodes = computed(() => new Map(props.graph.nodes.map(node => [node.id, node])))
const invalidEdges = computed(() => props.mode === 'view' ? [] : props.graph.edges.filter(edge => {
  const from = nodes.value.get(edge.from)
  const to = nodes.value.get(edge.to)
  return from === undefined || to === undefined || !from.outputs.some(port => port.id === edge.port)
    || !to.input || props.graph.edges.filter(candidate => candidate.from === edge.from && candidate.port === edge.port).length !== 1
}))
const invalidEdgeIds = computed(() => new Set(invalidEdges.value.map(edge => edge.id)))
const invalidEdge = (id: string): boolean => invalidEdgeIds.value.has(id)
const filteredTypes = computed(() => FLOW_NODE_TYPES.filter(type =>
  type.label.toLocaleLowerCase().includes(creatorQuery.value.toLocaleLowerCase())
  || type.type.includes(creatorQuery.value.toLocaleLowerCase())))
const routed = computed(() => routeFlow({ nodes: props.graph.nodes.map(node => ({ ...node, ...position(node) })), edges: props.graph.edges }))
const routes = computed(() => new Map(routed.value.routes.map(route => [route.id, route])))
const sceneWidth = computed(() => routed.value.width)
const sceneHeight = computed(() => routed.value.height)
const canvasViewport = useCanvasViewport(() => ({ width: sceneWidth.value, height: sceneHeight.value }),
  event => props.mode === 'view' || event.altKey, FLOW_CANVAS.minZoom)
const minimapNodes = computed(() => props.graph.nodes.map(node => ({ id: node.id, ...position(node),
  width: FLOW_CANVAS.nodeWidth, height: FLOW_CANVAS.nodeHeight, priority: 'primary' as const })))
const minimapVisible = computed(() => sceneWidth.value > canvasViewport.visibleRect.value.width
  || sceneHeight.value > canvasViewport.visibleRect.value.height)
onMounted(() => { const element = canvasHost.value?.element; if (element) canvasViewport.attach(element) })
let fittedInitially = false
watch(() => canvasViewport.visibleRect.value.width, width => {
  if (width > 0 && !fittedInitially) { fittedInitially = true; fit() }
})
watch(() => props.graph.nodes.map(node => `${node.id}:${node.x}:${node.y}`).join('|'), () => void nextTick(fit), { immediate: true })

const deleteEdgePosition = computed(() => {
  const edge = props.graph.edges.find(item => item.id === selectedEdge.value || item.id === hoveredEdge.value)
  if (edge === undefined) return null
  const from = nodes.value.get(edge.from)
  const to = nodes.value.get(edge.to)
  if (from === undefined || to === undefined) return null
  const label = routes.value.get(edge.id)?.label
  return label === undefined ? null : { id: edge.id, x: label.x, y: label.y }

})

function position(node: NodeCanvasNode): { x: number; y: number } {
  return previews.value[node.id] ?? { x: node.x, y: node.y }
}

function portY(node: NodeCanvasNode, index: number): number {
  return position(node).y + FLOW_CANVAS.nodeHeight / 2
    + (index - (node.outputs.length - 1) / 2) * FLOW_CANVAS.portOffset
}

function edgePath(id: string): string { return flowRoutePath(routes.value.get(id)?.points) }

function edgeLabel(id: string): { x: number; y: number } | undefined {
  return routes.value.get(id)?.label
}

function pointAt(clientX: number, clientY: number): { x: number; y: number } {
  const bounds = canvasHost.value?.element?.getBoundingClientRect()
  const left = bounds?.left ?? 0
  const top = bounds?.top ?? 0
  return {
    x: (clientX - left - canvasViewport.offset.value.x) / canvasViewport.zoom.value,
    y: (clientY - top - canvasViewport.offset.value.y) / canvasViewport.zoom.value,
  }
}

function point(event: PointerEvent): { x: number; y: number } {
  return pointAt(event.clientX, event.clientY)
}

function snap(value: number): number {
  return Math.max(0, Math.round(value / FLOW_CANVAS.grid) * FLOW_CANVAS.grid)
}

function selectNode(event: MouseEvent, id: string): void {
  canvasHost.value?.element?.focus()
  if (event.shiftKey) {
    selectedIds.value = selectedIds.value.includes(id)
      ? selectedIds.value.filter(selected => selected !== id)
      : [...selectedIds.value, id]
    emit('selection', selectedIds.value)
    emit('select', selectedIds.value.at(-1) ?? null)
  } else {
    selectedIds.value = [id]
    emit('selection', [id])
    emit('select', id)
  }
  selectedEdge.value = null
}

function focusNode(id: string): void {
  emit('select', id)
  emit('focus', id)
}

function startNode(event: PointerEvent, id: string): void {
  if (props.mode !== 'edit' || event.button !== 0) return
  if (event.shiftKey) return
  if (!selectedIds.value.includes(id)) {
    selectedIds.value = [id]
    emit('selection', [id])
    emit('select', id)
  }
  const positions = Object.fromEntries(props.graph.nodes
    .filter(node => selectedIds.value.includes(node.id))
    .map(node => [node.id, { x: node.x, y: node.y }]))
  gesture = { kind: 'node', x: event.clientX, y: event.clientY, ids: [...selectedIds.value], positions }
  ;(event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId)
}

function startBackground(event: PointerEvent): void {
  if (event.button !== 0 || event.target !== event.currentTarget) return
  selectedEdge.value = null
  hoveredEdge.value = null
  selectedIds.value = []
  emit('selection', [])
  emit('select', null)
  if (props.mode === 'view' || event.altKey) return
  gesture = { kind: 'box', x: event.clientX, y: event.clientY, ids: [], positions: {} }
  const start = point(event)
  box.value = { x: start.x, y: start.y, width: 0, height: 0 }
  ;(event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId)
}

function movePointer(event: PointerEvent): void {
  if (wire.value !== null) {
    const target = point(event)
    wire.value = { ...wire.value, ...target }
  }
  if (gesture === null) return
  if (gesture.kind === 'box') {
    const start = pointAt(gesture.x, gesture.y)
    const end = point(event)
    box.value = {
      x: Math.min(start.x, end.x),
      y: Math.min(start.y, end.y),
      width: Math.abs(end.x - start.x),
      height: Math.abs(end.y - start.y),
    }
  } else {
    const dx = (event.clientX - gesture.x) / canvasViewport.zoom.value
    const dy = (event.clientY - gesture.y) / canvasViewport.zoom.value
    previews.value = Object.fromEntries(gesture.ids.flatMap(id => {
      const original = gesture?.positions[id]
      return original === undefined ? [] : [[id, { x: snap(original.x + dx), y: snap(original.y + dy) }]]
    }))
  }
}

function endPointer(event: PointerEvent): void {
  if (gesture?.kind === 'node') {
    const first = gesture.ids.find(id => previews.value[id] !== undefined)
    const initial = first === undefined ? undefined : gesture.positions[first]
    const final = first === undefined ? undefined : previews.value[first]
    if (initial !== undefined && final !== undefined && (initial.x !== final.x || initial.y !== final.y)) {
      emit('move', gesture.ids, final.x - initial.x, final.y - initial.y)
    }
    previews.value = {}
  } else if (gesture?.kind === 'box' && box.value !== null) {
    const area = box.value
    const selection = props.graph.nodes.filter(node =>
      node.x < area.x + area.width
      && node.x + FLOW_CANVAS.nodeWidth > area.x
      && node.y < area.y + area.height
      && node.y + FLOW_CANVAS.nodeHeight > area.y).map(node => node.id)
    selectedIds.value = selection
    emit('selection', selection)
    emit('select', selection.at(-1) ?? null)
    box.value = null
  }
  gesture = null
  if (wire.value !== null) {
    const element = document.elementFromPoint?.(event.clientX, event.clientY)?.closest('[data-input-id]')
    const to = element?.getAttribute('data-input-id')
    if (to !== null && to !== undefined && to !== wire.value.from) {
      emit('connect', wire.value.from, wire.value.port, to)
    }
    wire.value = null
  }
}

function startWire(event: PointerEvent, from: string, port: string): void {
  if (props.mode !== 'edit') return
  event.stopPropagation()
  const target = point(event)
  wire.value = { from, port, ...target }
}

function finishWire(event: PointerEvent, to: string): void {
  if (wire.value === null || wire.value.from === to) return
  event.stopPropagation()
  emit('connect', wire.value.from, wire.value.port, to)
  wire.value = null
}

function selectEdge(id: string): void {
  canvasHost.value?.element?.focus()
  selectedEdge.value = id
  selectedIds.value = []
  emit('selection', [])
  emit('select', null)
}

function openCreator(from: string | null = null, port: string | null = null): void {
  if (props.mode !== 'edit') return
  creatorSource.value = from === null || port === null ? null : { from, port }
  creatorQuery.value = ''
  creatorOpen.value = true
  void nextTick(() => creatorSearch.value?.focus())
}

function insert(type: string, x: number, y: number): void {
  emit('insert', type, snap(x), snap(y), creatorSource.value?.from ?? null, creatorSource.value?.port ?? null)
  creatorOpen.value = false
  creatorSource.value = null
}

function insertAtCenter(type: string): void {
  const bounds = canvasHost.value?.element?.getBoundingClientRect()
  const x = ((bounds?.width ?? sceneWidth.value) / 2 - canvasViewport.offset.value.x) / canvasViewport.zoom.value
  const y = ((bounds?.height ?? sceneHeight.value) / 2 - canvasViewport.offset.value.y) / canvasViewport.zoom.value
  insert(type, x, y)
}

function dropType(event: DragEvent): void {
  if (props.mode !== 'edit') return
  const type = event.dataTransfer?.getData('text/plain')
  if (type === undefined || !FLOW_NODE_TYPES.some(entry => entry.type === type)) return
  const bounds = canvasHost.value?.element?.getBoundingClientRect()
  const x = ((event.clientX - (bounds?.left ?? 0)) - canvasViewport.offset.value.x) / canvasViewport.zoom.value
  const y = ((event.clientY - (bounds?.top ?? 0)) - canvasViewport.offset.value.y) / canvasViewport.zoom.value
  insert(type, x, y)
}

function dropOnPort(event: DragEvent, from: string, port: string): void {
  event.preventDefault()
  event.stopPropagation()
  const type = event.dataTransfer?.getData('text/plain')
  if (type === undefined || !FLOW_NODE_TYPES.some(entry => entry.type === type)) return
  const node = nodes.value.get(from)
  if (node === undefined) return
  emit('insert', type, snap(node.x + FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap),
    snap(node.y), from, port)
  creatorOpen.value = false
}

function keydown(event: KeyboardEvent): void {
  if (props.mode !== 'edit') return
  const target = event.target as HTMLElement
  if (target.matches('input, textarea, select') && event.key !== 'Escape') return
  const modifier = event.metaKey || event.ctrlKey
  if (event.key === 'Tab') {
    event.preventDefault()
    openCreator()
  } else if (event.key === 'Delete' || event.key === 'Backspace') {
    event.preventDefault()
    if (selectedEdge.value !== null) emit('deleteEdge', selectedEdge.value)
    else if (selectedIds.value.length > 0) emit('deleteNodes', selectedIds.value)
    selectedEdge.value = null
  } else if (modifier && event.key.toLowerCase() === 'z') {
    event.preventDefault()
    if (event.shiftKey) emit('redo')
    else emit('undo')
  } else if (modifier && event.key.toLowerCase() === 'c') {
    event.preventDefault()
    emit('copy', selectedIds.value)
  } else if (modifier && event.key.toLowerCase() === 'v') {
    event.preventDefault()
    emit('paste')
  } else if (modifier && event.key.toLowerCase() === 'd') {
    event.preventDefault()
    emit('duplicate', selectedIds.value)
  } else if (event.key === 'Escape') {
    creatorOpen.value = false
    wire.value = null
  }
}

function fit(): void { canvasViewport.fitToView() }
function changeZoom(direction: -1 | 1): void {
  const factor = direction < 0 ? 1 / FLOW_CANVAS.zoomFactor : FLOW_CANVAS.zoomFactor
  const bounds = canvasHost.value?.element?.getBoundingClientRect()
  if (bounds) canvasViewport.zoomAt(factor, bounds.left + bounds.width / 2, bounds.top + bounds.height / 2)
}
function centerFromMinimap(point: { x: number; y: number }): void {
  canvasViewport.centerOn({ left: point.x, top: point.y, width: 0, height: 0 }, false, true)
}
</script>

<template>
  <GcCanvasHost
    ref="canvasHost"
    class="node-canvas"
    :class="{ 'node-canvas-view': mode === 'view' }"
    :style="{ '--flow-node-width': `${FLOW_CANVAS.nodeWidth}px`, '--flow-node-height': `${FLOW_CANVAS.nodeHeight}px`, '--flow-port-size': `${FLOW_CANVAS.portSize}px` }"
    tabindex="0"
    data-ui="node-canvas"
    @keydown="keydown"
    @pointerdown="startBackground"
    @pointermove="movePointer"
    @pointerup="endPointer"
    @dragover.prevent
    @drop="dropType"
  >
    <div class="node-canvas-stage" :style="{ transform: `translate(${canvasViewport.offset.value.x}px, ${canvasViewport.offset.value.y}px) scale(${canvasViewport.zoom.value})`, width: `${sceneWidth}px`, height: `${sceneHeight}px` }">
      <svg class="node-canvas-wires" :width="sceneWidth" :height="sceneHeight" @pointerdown="startBackground">
        <template v-for="edge in graph.edges" :key="edge.id">
          <template v-if="nodes.get(edge.from) && nodes.get(edge.to)">
            <path
              :d="edgePath(edge.id)"
              class="node-canvas-wire-hit"
              :data-edge="edge.id"
              @click.stop="mode === 'edit' && selectEdge(edge.id)"
              @mouseenter="hoveredEdge = edge.id"
            />
            <GcCanvasEdgePath
              :d="edgePath(edge.id)"
              class="node-canvas-wire"
              :class="{ taken: edge.taken, selected: selectedEdge === edge.id, invalid: invalidEdge(edge.id) }"
            />
            <GcCanvasEdgeLabel
              v-if="mode === 'view' && edgeLabel(edge.id)"
              :x="edgeLabel(edge.id)!.x" :y="edgeLabel(edge.id)!.y"
              :label="flowEdgeLabel(edge)"
            />
          </template>
        </template>
        <GcCanvasEdgePath
          v-if="wire && nodes.get(wire.from)"
          :d="`M ${nodes.get(wire.from)!.x + FLOW_CANVAS.nodeWidth} ${portY(nodes.get(wire.from)!, nodes.get(wire.from)!.outputs.findIndex(output => output.id === wire!.port))} L ${wire.x} ${wire.y}`"
          class="node-canvas-wire draft"
        />
      </svg>
      <div class="node-canvas-background" @pointerdown="startBackground" />
      <GcCanvasNodeCard
        v-for="node in graph.nodes"
        :key="node.id"
        class="node-canvas-card"
        :class="[node.state, { selected: selectedIds.includes(node.id), invalid: node.problems.length > 0 }]"
        :style="{ left: `${position(node).x}px`, top: `${position(node).y}px` }"
        :data-node="node.id"
        @click.stop="selectNode($event, node.id)"
        @dblclick.stop="focusNode(node.id)"
        @pointerdown.stop="startNode($event, node.id)"
      >
        <span class="node-canvas-icon"><GcIcon name="agents" size="row" /></span>
        <strong>{{ node.label }}</strong>
        <small>{{ node.subtitle }}<span v-if="node.attemptLabel"> · {{ node.attemptLabel }}</span><span v-if="node.durationLabel"> · {{ node.durationLabel }}</span></small>
        <GcStatusPill v-if="mode === 'view'" class="node-canvas-status" :tone="node.state === 'done' ? 'passed' : node.state === 'failed' || node.state === 'attention' ? 'failed' : node.state === 'running' || node.state === 'waiting' ? 'running' : 'neutral'" :label="node.state"><GcIcon :name="node.state === 'done' ? 'check' : node.state === 'failed' ? 'failed' : node.state === 'attention' ? 'warning' : 'clock'" size="chip" /></GcStatusPill>
        <div v-if="mode === 'view' && node.checkpoint" class="node-canvas-checkpoint">
          <GcBareButton type="button" :aria-label="FLOW_COPY.approve" @click.stop="emit('approve', node.id)">{{ FLOW_COPY.approve }}</GcBareButton>
          <GcBareButton type="button" :aria-label="FLOW_COPY.reject" @click.stop="emit('reject', node.id)">{{ FLOW_COPY.reject }}</GcBareButton>
        </div>
        <span v-if="node.problems.length" class="node-canvas-invalid" :title="node.problems.join('; ')">{{ FLOW_COPY.invalidNode }}</span>
        <GcCanvasPort
          v-if="mode === 'edit' && node.input"
          type="button"
          class="node-canvas-port input"
          :aria-label="`${node.label} ${FLOW_COPY.portInput}`"
          :data-input-id="node.id"
          @pointerup.stop="finishWire($event, node.id)"
          @pointerdown.stop
        />
        <template v-if="mode === 'edit'">
          <GcCanvasPort
            v-for="(output, index) in node.outputs"
            :key="output.id"
            type="button"
            class="node-canvas-port output"
            :style="{ top: `${FLOW_CANVAS.nodeHeight / 2 + (index - (node.outputs.length - 1) / 2) * FLOW_CANVAS.portOffset}px` }"
            :aria-label="`${node.label} ${output.label}`"
            :data-output="output.id"
            @pointerdown.stop="startWire($event, node.id, output.id)"
            @dragover.prevent
            @drop="dropOnPort($event, node.id, output.id)"
            @click.stop="openCreator(node.id, output.id)"
          ><span>{{ output.label }}</span></GcCanvasPort>
        </template>
      </GcCanvasNodeCard>
      <div
        v-if="box && mode === 'edit'"
        class="node-canvas-selection"
        :style="{ left: `${box.x}px`, top: `${box.y}px`, width: `${box.width}px`, height: `${box.height}px` }"
      />
      <GcBareButton
        v-if="mode === 'edit' && selectedEdge && deleteEdgePosition"
        type="button"
        class="node-canvas-edge-delete"
        :style="{ left: `${deleteEdgePosition.x}px`, top: `${deleteEdgePosition.y}px` }"
        :aria-label="FLOW_COPY.deleteEdge"
        @click="emit('deleteEdge', deleteEdgePosition.id)"
      >×</GcBareButton>
    </div>
    <div class="node-canvas-tools">
      <GcButton v-if="mode === 'edit'" size="row" :aria-label="FLOW_COPY.creator" data-ui="flow.add-node" @click="openCreator()">{{ FLOW_COPY.creator }}</GcButton>
      <GcCanvasControls :zoom-percent="Math.round(canvasViewport.zoom.value * FLOW_CANVAS.percent)"
        :auto-layout="mode === 'edit'" :auto-layout-label="FLOW_COPY.autoLayout"
        @zoom-out="changeZoom(-1)" @zoom-in="changeZoom(1)" @fit="fit" @layout="emit('layout')" />
    </div>
    <GcCanvasMinimap v-if="minimapVisible && mode === 'view'" class="node-canvas-minimap"
      :nodes="minimapNodes" :content-width="sceneWidth" :content-height="sceneHeight"
      :visible-rect="canvasViewport.visibleRect.value" @center="centerFromMinimap" />
    <ul v-if="invalidEdges.length" class="node-canvas-problems">
      <li v-for="edge in invalidEdges" :key="edge.id">{{ FLOW_COPY.invalidConnection }}: {{ edge.id }}</li>
    </ul>
    <div v-if="creatorOpen && mode === 'edit'" class="node-canvas-creator" data-ui="flow.node-creator">
      <GcTextInput ref="creatorSearch" v-model="creatorQuery" type="search" :placeholder="FLOW_COPY.searchNodes" :aria-label="FLOW_COPY.searchNodes" />
      <template v-for="group in FLOW_GROUPS" :key="group">
        <section v-if="filteredTypes.some(type => type.group === group)">
          <h4>{{ group }}</h4>
          <GcBareButton
            v-for="type in filteredTypes.filter(item => item.group === group)"
            :key="type.type"
            type="button"
            draggable="true"
            :data-type="type.type"
            @dragstart="$event.dataTransfer?.setData('text/plain', type.type)"
            @click="insertAtCenter(type.type)"
          >{{ type.icon }} {{ type.label }}</GcBareButton>
        </section>
      </template>
    </div>
  </GcCanvasHost>
</template>

<style scoped>
.node-canvas { position: relative; flex: 1; min-width: 0; min-height: 0; overflow: hidden; outline: none; background-color: var(--gc-panel); background-image: radial-gradient(var(--gc-bd) var(--gc-size-1), transparent var(--gc-size-1)); background-size: var(--gc-size-16) var(--gc-size-16); }
.node-canvas-stage { position: absolute; left: 0; top: 0; transform-origin: 0 0; }
.node-canvas-wires, .node-canvas-background { position: absolute; inset: 0; }
.node-canvas-background { pointer-events: none; }
.node-canvas-wire { fill: none; stroke: var(--gc-bd); stroke-width: var(--gc-size-2); pointer-events: none; }
.node-canvas-wire.taken { stroke: var(--gc-ac); stroke-width: var(--gc-size-3); }
.node-canvas-wire.selected, .node-canvas-wire.draft { stroke: var(--gc-ac2); }
.node-canvas-wire.invalid { stroke: var(--gc-red); }
.node-canvas-wire-hit { fill: none; stroke: transparent; stroke-width: var(--gc-size-24); cursor: pointer; }
.node-canvas-wire-label { fill: var(--gc-tx3); text-anchor: middle; font-size: var(--gc-size-11); pointer-events: none; }
.node-canvas-card { position: absolute; display: grid; grid-template-columns: var(--gc-size-28) 1fr; grid-template-rows: 1fr 1fr; column-gap: var(--gc-size-8); align-items: center; width: var(--flow-node-width); height: var(--flow-node-height); padding: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); box-shadow: 0 var(--gc-size-2) var(--gc-size-8) var(--gc-shadow); cursor: pointer; }
.node-canvas-card.selected { border-color: var(--gc-ac); box-shadow: 0 0 0 var(--gc-size-2) var(--gc-acbg); }
.node-canvas-card.invalid, .node-canvas-card.failed { border-color: var(--gc-red); }
.node-canvas-card.running, .node-canvas-card.waiting { border-color: var(--gc-amber); }
.node-canvas-card.done { border-color: var(--gc-green); }
.node-canvas-icon { grid-row: 1 / 3; display: grid; place-items: center; width: var(--gc-size-28); height: var(--gc-size-28); border-radius: var(--gc-size-6); background: var(--gc-acbg); color: var(--gc-ac2); }
.node-canvas-card strong { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-14); }
.node-canvas-card small { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.node-canvas-invalid { position: absolute; right: var(--gc-size-4); top: calc(-1 * var(--gc-size-8)); border-radius: var(--gc-size-4); background: var(--gc-red); color: var(--gc-elev); padding: 0 var(--gc-size-4); font-size: var(--gc-size-11); }
.node-canvas-port { position: absolute; top: 50%; display: grid; place-items: center; width: var(--flow-port-size); height: var(--flow-port-size); border: var(--gc-size-2) solid var(--gc-ac); border-radius: 50%; background: var(--gc-elev); transform: translateY(-50%); }
.node-canvas-port.input { left: calc(-1 * var(--gc-size-12)); }
.node-canvas-port.output { right: calc(-1 * var(--gc-size-12)); }
.node-canvas-port.output span { position: absolute; left: var(--gc-size-24); padding: var(--gc-size-2) var(--gc-size-4); border-radius: var(--gc-size-4); background: var(--gc-elev); color: var(--gc-tx2); font-size: var(--gc-size-10); white-space: nowrap; }
.node-canvas-minimap { position: absolute; right: var(--gc-size-12); bottom: var(--gc-size-12); }
.node-canvas-tools { position: absolute; left: var(--gc-size-12); bottom: var(--gc-size-12); display: flex; gap: var(--gc-size-4); padding: var(--gc-size-4); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); }
.node-canvas-problems { position: absolute; right: var(--gc-size-12); bottom: var(--gc-size-12); max-width: var(--gc-size-260); padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-red); border-radius: var(--gc-size-4); background: var(--gc-elev); color: var(--gc-red); font-size: var(--gc-size-11); }
.node-canvas-creator { position: absolute; left: var(--gc-size-12); bottom: var(--gc-size-56); width: var(--gc-size-260); max-height: 60%; overflow: auto; padding: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); box-shadow: 0 var(--gc-size-4) var(--gc-size-16) var(--gc-shadow); }
.node-canvas-creator input { width: 100%; padding: var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); }
.node-canvas-creator h4 { margin: var(--gc-size-8) 0 var(--gc-size-4); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.node-canvas-creator section button { display: block; width: 100%; padding: var(--gc-size-6); text-align: left; }
.node-canvas-selection { position: absolute; border: var(--gc-size-1) solid var(--gc-ac); background: var(--gc-acbg); pointer-events: none; }
.node-canvas-edge-delete { position: absolute; display: grid; place-items: center; width: var(--gc-size-24); height: var(--gc-size-24); border-radius: 50%; background: var(--gc-elev); border: var(--gc-size-1) solid var(--gc-ac); transform: translate(-50%, -50%); }
.node-canvas-view .node-canvas-card { cursor: default; }
.node-canvas-status { position: absolute; right: var(--gc-size-8); top: var(--gc-size-8); color: var(--gc-ac2); }
.node-canvas-checkpoint { position: absolute; top: calc(100% + var(--gc-size-4)); left: 0; display: flex; gap: var(--gc-size-4); z-index: 1; }
.node-canvas-checkpoint button { padding: var(--gc-size-4) var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-ac); border-radius: var(--gc-size-4); background: var(--gc-elev); }
</style>
