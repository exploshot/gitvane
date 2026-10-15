<script setup lang="ts">
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import GcCanvasHost from '@/components/organisms/GcCanvasHost.vue'
import GcCanvasControls from '@/components/molecules/GcCanvasControls.vue'
import GcCanvasMinimap from '@/components/molecules/GcCanvasMinimap.vue'
import GcFlowNodeContent from '@/components/molecules/GcFlowNodeContent.vue'
import GcCanvasEdgePath from '@/components/atoms/GcCanvasEdgePath.vue'
import GcCanvasEdgeLabel from '@/components/atoms/GcCanvasEdgeLabel.vue'
import GcCanvasPort from '@/components/atoms/GcCanvasPort.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { calculateCanvasFit, canvasRectIntersects, useCanvasViewport } from '@/composables/useCanvasViewport'
import { canvasPixelRatio, interfaceCoordinateScale } from '@/composables/interfaceScale'
import type { CanvasFitInsets, CanvasRect } from '@/composables/useCanvasViewport'
import { CANVAS_ARROW, CANVAS_KEYBOARD, CANVAS_MINIMAP, CANVAS_OVERLAY_INSET } from '@/constants/canvas'
import { FLOW_CANVAS, FLOW_COPY, FLOW_GROUPS, FLOW_NODE_TYPES } from '@/constants/flows'
import { MAX_UI_FONT_SIZE_PX } from '@/constants/settings'
import type { NodeCanvasGraph, NodeCanvasNode } from '@/types/nodeCanvas'
import { flowEntryNode, flowNodeHeight, flowPortOffset, flowRoutePath, routeFlow } from '@/composables/flowLayout'
import type { FlowLabel } from '@/composables/flowLayout'

const props = defineProps<{
  graph: NodeCanvasGraph
  mode: 'edit' | 'view'
  selectedId: string | null
  inspectorOpen?: boolean
  checkpointPending?: boolean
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
  collapseInspector: []
  checkpoint: [action: 'approve' | 'reject', nodeId: string, revision: number]
}>()

function emitCheckpoint(event: MouseEvent, action: 'approve' | 'reject', node: NodeCanvasNode): void {
  const revision = node.run?.checkpointRevision
  if (event.detail > 1 || revision === null || revision === undefined) return
  emit('checkpoint', action, node.id, revision)
}

const canvasHost = ref<InstanceType<typeof GcCanvasHost> | null>(null)
const creatorSearch = ref<InstanceType<typeof GcSearchInput> | null>(null)
const creatorAnchor = ref<HTMLElement | null>(null)
const selectedIds = ref<string[]>([])
const selectedEdge = ref<string | null>(null)
const hoveredEdge = ref<string | null>(null)
const creatorOpen = ref(false)
const creatorQuery = ref('')
const creatorSource = ref<{ from: string; port: string } | null>(null)
const wire = ref<{ from: string; port: string; x: number; y: number } | null>(null)
const box = ref<{ x: number; y: number; width: number; height: number } | null>(null)
const previews = ref<Record<string, { x: number; y: number }>>({})
const minimapOpen = ref(false)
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
const fitBounds = computed(() => routed.value.bounds)
function fitInsets(): CanvasFitInsets {
  const padding = FLOW_CANVAS.fitPadding
  const minimap = minimapOpen.value ? CANVAS_OVERLAY_INSET : 0
  const insets = {
    left: padding, top: padding,
    right: padding + (minimapOpen.value ? CANVAS_MINIMAP.width + minimap : 0),
    bottom: padding + (minimapOpen.value ? CANVAS_MINIMAP.height + minimap : 0),
  }
  const host = canvasHost.value?.element
  const toolbar = host?.querySelector<HTMLElement>('.node-canvas-tools')
  if (host === undefined || host === null || toolbar === undefined || toolbar === null) return insets
  const toolbarBounds = toolbar.getBoundingClientRect()
  if (toolbarBounds.width <= 0 || toolbarBounds.height <= 0) return insets
  const hostBounds = host.getBoundingClientRect()
  const scale = interfaceCoordinateScale()
  const overlay: CanvasRect = { left: (toolbarBounds.left - hostBounds.left) / scale,
    top: (toolbarBounds.top - hostBounds.top) / scale, width: toolbarBounds.width / scale, height: toolbarBounds.height / scale }
  const fit = calculateCanvasFit(fitBounds.value, canvasViewport.hostSize.value, insets)
  const obstructed = props.graph.nodes.some(node => canvasRectIntersects(overlay, {
    left: fit.offset.x + position(node).x * fit.zoom,
    top: fit.offset.y + position(node).y * fit.zoom,
    width: FLOW_CANVAS.nodeWidth * fit.zoom,
    height: flowNodeHeight(node) * fit.zoom,
  }))
  return obstructed ? { ...insets, bottom: Math.max(insets.bottom,
    canvasViewport.hostSize.value.height - overlay.top + padding) } : insets
}
const canvasViewport = useCanvasViewport(() => ({ width: sceneWidth.value, height: sceneHeight.value }),
  event => props.mode === 'view' || event.altKey, FLOW_CANVAS.minZoom, fitInsets,
  () => fitBounds.value, () => canvasViewport.interactionRevision.value === fittedRevision,
  () => { const entry = flowEntryNode(props.graph); return entry === undefined ? undefined : position(entry).x })
const portLabelsFit = computed(() => FLOW_CANVAS.nodeOutputPitch * canvasViewport.zoom.value
  >= Math.max(FLOW_CANVAS.minPortLabelSize, MAX_UI_FONT_SIZE_PX * canvasViewport.zoom.value))
const stageOffset = computed(() => {
  const ratio = canvasPixelRatio()
  return {
    x: Math.round(canvasViewport.offset.value.x * ratio) / ratio,
    y: Math.round(canvasViewport.offset.value.y * ratio) / ratio,
  }
})
const minimapNodes = computed(() => props.graph.nodes.map(node => ({ id: node.id, ...position(node),
  width: FLOW_CANVAS.nodeWidth, height: flowNodeHeight(node), priority: 'primary' as const })))
const graphSignature = computed(() => JSON.stringify({
  nodes: props.graph.nodes.map(node => [node.id, node.x, node.y, node.outputs.length]),
  edges: props.graph.edges.map(edge => [edge.id, edge.from, edge.to, edge.port, edge.label]),
}))
let fittedRevision = canvasViewport.interactionRevision.value
onMounted(() => { const element = canvasHost.value?.element; if (element) canvasViewport.attach(element) })
watch(() => [canvasViewport.hostSize.value.width, canvasViewport.hostSize.value.height], ([width, height]) => {
  if (width > 0 && height > 0 && canvasViewport.interactionRevision.value === fittedRevision) fit()
})
watch(graphSignature, () => void nextTick(() => {
  const rect = canvasViewport.visibleRect.value
  if (rect.width > 0 && rect.height > 0) fit()
}), { immediate: true })

const deleteEdgePosition = computed(() => {
  const edge = props.graph.edges.find(item => item.id === selectedEdge.value || item.id === hoveredEdge.value)
  if (edge === undefined) return null
  const from = nodes.value.get(edge.from)
  const to = nodes.value.get(edge.to)
  if (from === undefined || to === undefined) return null
  const route = routes.value.get(edge.id)
  const anchor = route?.label ?? route?.points[1]
  return anchor === undefined ? null : { id: edge.id, x: anchor.x, y: anchor.y }

})

function position(node: NodeCanvasNode): { x: number; y: number } {
  return previews.value[node.id] ?? { x: node.x, y: node.y }
}

function portY(node: NodeCanvasNode, index: number): number {
  return position(node).y + flowNodeHeight(node) / 2
    + flowPortOffset(node, index)
}

function edgePath(id: string): string { return flowRoutePath(routes.value.get(id)?.points) }

function edgeLabel(id: string): FlowLabel | undefined {
  return routes.value.get(id)?.label
}

function pointAt(clientX: number, clientY: number): { x: number; y: number } {
  const bounds = canvasHost.value?.element?.getBoundingClientRect()
  const left = bounds?.left ?? 0
  const top = bounds?.top ?? 0
  return {
    x: ((clientX - left) / interfaceCoordinateScale() - canvasViewport.offset.value.x) / canvasViewport.zoom.value,
    y: ((clientY - top) / interfaceCoordinateScale() - canvasViewport.offset.value.y) / canvasViewport.zoom.value,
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
    const dx = (event.clientX - gesture.x) / interfaceCoordinateScale() / canvasViewport.zoom.value
    const dy = (event.clientY - gesture.y) / interfaceCoordinateScale() / canvasViewport.zoom.value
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
      && node.y + flowNodeHeight(node) > area.y).map(node => node.id)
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
  creatorAnchor.value = document.activeElement instanceof HTMLElement ? document.activeElement : null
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
  const x = ((bounds?.width ?? sceneWidth.value) / interfaceCoordinateScale() / 2 - canvasViewport.offset.value.x) / canvasViewport.zoom.value
  const y = ((bounds?.height ?? sceneHeight.value) / interfaceCoordinateScale() / 2 - canvasViewport.offset.value.y) / canvasViewport.zoom.value
  insert(type, x, y)
}

function dropType(event: DragEvent): void {
  if (props.mode !== 'edit') return
  const type = event.dataTransfer?.getData('text/plain')
  if (type === undefined || !FLOW_NODE_TYPES.some(entry => entry.type === type)) return
  const bounds = canvasHost.value?.element?.getBoundingClientRect()
  const x = ((event.clientX - (bounds?.left ?? 0)) / interfaceCoordinateScale() - canvasViewport.offset.value.x) / canvasViewport.zoom.value
  const y = ((event.clientY - (bounds?.top ?? 0)) / interfaceCoordinateScale() - canvasViewport.offset.value.y) / canvasViewport.zoom.value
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
  if (event.key === CANVAS_KEYBOARD.fitKey && event.target === canvasHost.value?.element
    && !event.altKey && !event.ctrlKey && !event.metaKey) {
    event.preventDefault()
    event.stopImmediatePropagation()
    fit()
    return
  }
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

function fit(collapseInspector = false): void {
  const host = canvasViewport.hostSize.value
  if (host.width <= 0 || host.height <= 0) return
  const naturalZoom = calculateCanvasFit(fitBounds.value, host, fitInsets()).zoom
  if (collapseInspector && naturalZoom < FLOW_CANVAS.minZoom && props.inspectorOpen) {
    emit('collapseInspector')
    return
  }
  canvasViewport.fitToView(Math.min(FLOW_CANVAS.minZoom, naturalZoom))
  fittedRevision = canvasViewport.interactionRevision.value
}
function toggleMinimap(): void {
  minimapOpen.value = !minimapOpen.value
  fit()
}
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
    :style="{ '--flow-node-width': `${FLOW_CANVAS.nodeWidth}px`, '--flow-node-height': `${FLOW_CANVAS.nodeHeight}px`, '--flow-checkpoint-height': `${FLOW_CANVAS.nodeCheckpointHeight}px`, '--flow-port-size': `${FLOW_CANVAS.portSize}px`, '--flow-node-title-size': `${FLOW_CANVAS.nodeTitleFontSize}px` }"
    tabindex="0"
    data-ui="node-canvas"
    @keydown="keydown"
    @pointerdown="startBackground"
    @pointermove="movePointer"
    @pointerup="endPointer"
    @dragover.prevent
    @drop="dropType"
  >
    <div class="node-canvas-stage" :style="{ transform: `translate(${stageOffset.x}px, ${stageOffset.y}px) scale(${canvasViewport.zoom.value})`, width: `${sceneWidth}px`, height: `${sceneHeight}px`, '--flow-port-label-min-font-size': `${FLOW_CANVAS.minPortLabelSize / canvasViewport.zoom.value}px` }">
      <svg class="node-canvas-wires" :width="sceneWidth" :height="sceneHeight" @pointerdown="startBackground">
        <defs><marker id="flow-canvas-arrow" :viewBox="CANVAS_ARROW.viewBox" :refX="CANVAS_ARROW.refX" :refY="CANVAS_ARROW.refY" :markerWidth="CANVAS_ARROW.size" :markerHeight="CANVAS_ARROW.size" orient="auto-start-reverse"><path :d="CANVAS_ARROW.path" class="node-canvas-arrow" /></marker></defs>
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
              :data-edge-id="edge.id"
              marker-end="url(#flow-canvas-arrow)"
              class="node-canvas-wire"
              :class="{ taken: edge.taken, selected: selectedEdge === edge.id, invalid: invalidEdge(edge.id) }"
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
      <article
        v-for="node in graph.nodes"
        :key="node.id"
        class="node-canvas-card"
        :class="[node.state, { selected: selectedIds.includes(node.id), invalid: node.problems.length > 0 }]"
        :style="{ left: `${position(node).x}px`, top: `${position(node).y}px`, height: `${flowNodeHeight(node)}px` }"
        :data-node="node.id"
        @click.stop="selectNode($event, node.id)"
        @dblclick.stop="focusNode(node.id)"
        @pointerdown.stop="startNode($event, node.id)"
      >
        <GcFlowNodeContent :node="node" :view="mode === 'view'" />
        <div v-if="mode === 'view' && node.run?.checkpoint" class="node-canvas-checkpoint" data-ui="flow.canvas-checkpoint">
          <GcButton size="content" :disabled="checkpointPending" data-ui="flow.canvas-approve" @click.stop="emitCheckpoint($event, 'approve', node)">{{ FLOW_COPY.approve }}</GcButton>
          <GcButton size="content" :disabled="checkpointPending" data-ui="flow.canvas-reject" @click.stop="emitCheckpoint($event, 'reject', node)">{{ FLOW_COPY.reject }}</GcButton>
        </div>
        <GcStatusPill v-if="node.problems.length" class="node-canvas-invalid" tone="danger" :label="FLOW_COPY.invalidNode" :title="node.problems.join('; ')" />
        <GcCanvasPort
          v-if="mode === 'edit' && node.input"
          type="button"
          class="node-canvas-port input"
          :style="{ top: `${FLOW_CANVAS.nodeOutputTop}px` }"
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
            :style="{ top: `${flowNodeHeight(node) / 2 + flowPortOffset(node, index)}px` }"
            :aria-label="`${node.label} ${output.label}`"
            :data-output="output.id"
            @pointerdown.stop="startWire($event, node.id, output.id)"
            @dragover.prevent
            @drop="dropOnPort($event, node.id, output.id)"
            @click.stop="openCreator(node.id, output.id)"
          ><span v-if="node.outputs.length < 2 || portLabelsFit">{{ output.label }}</span></GcCanvasPort>
        </template>
        <template v-if="mode === 'view' && (node.outputs.length < 2 || portLabelsFit)">
          <span v-for="(output, index) in node.outputs" :key="output.id"
            class="node-canvas-output-label" :style="{ top: `${flowNodeHeight(node) / 2 + flowPortOffset(node, index)}px` }">{{ output.label }}</span>
        </template>
      </article>
      <GcCanvasEdgeLabel v-for="edge in graph.edges.filter(item => edgeLabel(item.id) !== undefined)" :key="edge.id"
        :text="edge.label" :x="edgeLabel(edge.id)!.x" :y="edgeLabel(edge.id)!.y"
        :width="edgeLabel(edge.id)!.width" :height="edgeLabel(edge.id)!.height" />
      <div
        v-if="box && mode === 'edit'"
        class="node-canvas-selection"
        :style="{ left: `${box.x}px`, top: `${box.y}px`, width: `${box.width}px`, height: `${box.height}px` }"
      />
      <GcIconButton
        v-if="mode === 'edit' && selectedEdge && deleteEdgePosition"
        :label="FLOW_COPY.deleteEdge" icon="x"
        class="node-canvas-edge-delete"
        :style="{ left: `${deleteEdgePosition.x}px`, top: `${deleteEdgePosition.y}px` }"
        :aria-label="FLOW_COPY.deleteEdge"
        @click="emit('deleteEdge', deleteEdgePosition.id)"
      />
    </div>
    <GcCanvasControls class="node-canvas-tools" :zoom-percent="Math.round(canvasViewport.zoom.value * FLOW_CANVAS.percent)"
      :add-node="mode === 'edit'" :add-node-label="FLOW_COPY.creator"
      :auto-layout="mode === 'edit'" :auto-layout-label="FLOW_COPY.autoLayout"
      :minimap="graph.nodes.length > 0" :minimap-open="minimapOpen"
      @zoom-out="changeZoom(-1)" @zoom-in="changeZoom(1)" @fit="fit(true)" @layout="emit('layout')" @add-node="openCreator()" @toggle-minimap="toggleMinimap" />
    <GcCanvasMinimap v-if="minimapOpen" class="node-canvas-minimap"
      :nodes="minimapNodes" :content-width="sceneWidth" :content-height="sceneHeight"
      :visible-rect="canvasViewport.visibleRect.value" @center="centerFromMinimap" />
    <GcPopover v-if="creatorOpen && mode === 'edit'" inline :anchor="creatorAnchor" :label="FLOW_COPY.creator" placement="belowStart" class="node-canvas-creator" data-ui="flow.node-creator" @close="creatorOpen = false">
      <GcToolbar :label="FLOW_COPY.searchNodes" density="compact"><template #start><GcSearchInput ref="creatorSearch" v-model="creatorQuery" :placeholder="FLOW_COPY.searchNodes" :label="FLOW_COPY.searchNodes" /></template></GcToolbar>
      <template v-for="group in FLOW_GROUPS" :key="group">
        <section v-if="filteredTypes.some(type => type.group === group)">
          <GcSectionHeader variant="eyebrow" as="h4" :title="group" class="mt-gc-8 mb-gc-4" />
          <GcMenuItem
            v-for="type in filteredTypes.filter(item => item.group === group)"
            :key="type.type"
            type="button"
            draggable="true"
            :data-type="type.type"
            @dragstart="$event.dataTransfer?.setData('text/plain', type.type)"
            @click="insertAtCenter(type.type)"
          >{{ type.icon }} {{ type.label }}</GcMenuItem>
        </section>
      </template>
    </GcPopover>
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
.node-canvas-arrow { fill: var(--gc-bd); }
.node-canvas-wire-hit { fill: none; stroke: transparent; stroke-width: var(--gc-size-24); cursor: pointer; }
.node-canvas-card { position: absolute; display: grid; grid-template-columns: var(--gc-size-20) 1fr; grid-template-rows: var(--gc-size-20) var(--gc-size-16); column-gap: var(--gc-size-8); align-content: start; align-items: center; width: var(--flow-node-width); height: var(--flow-node-height); padding: var(--gc-size-8) var(--gc-size-10); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); box-shadow: 0 var(--gc-size-2) var(--gc-size-8) var(--gc-shadow); cursor: pointer; }
.node-canvas-card.selected { border-color: var(--gc-ac); box-shadow: 0 0 0 var(--gc-size-2) var(--gc-acbg); }
.node-canvas-card.invalid, .node-canvas-card.failed { border-color: var(--gc-red); }
.node-canvas-card.running, .node-canvas-card.waiting { border-color: var(--gc-amber); }
.node-canvas-card.done { border-color: var(--gc-green); }
.node-canvas-invalid { position: absolute; right: var(--gc-size-4); top: calc(-1 * var(--gc-size-8)); }
.node-canvas-port { position: absolute; top: 50%; display: grid; place-items: center; width: var(--flow-port-size); height: var(--flow-port-size); border: var(--gc-size-2) solid var(--gc-ac); border-radius: 50%; background: var(--gc-elev); transform: translateY(-50%); }
.node-canvas-port.input { left: calc(-1 * var(--flow-port-size) / 2); }
.node-canvas-port.output { right: calc(-1 * var(--flow-port-size) / 2); }
.node-canvas-port.output span, .node-canvas-output-label { position: absolute; padding: 0 var(--gc-size-4); border-radius: var(--gc-size-4); color: var(--gc-tx); font-size: max(var(--gc-ui-font-size), var(--flow-port-label-min-font-size)); line-height: 1; white-space: nowrap; }
.node-canvas-port.output span { right: calc(100% + var(--gc-size-8)); background: var(--gc-elev); }
.node-canvas-output-label { right: var(--gc-size-12); transform: translateY(-50%); pointer-events: none; }
.node-canvas-minimap { position: absolute; right: var(--gc-size-12); bottom: var(--gc-size-12); z-index: 2; }
.node-canvas-tools { position: absolute; left: var(--gc-size-12); bottom: var(--gc-size-12); }
.node-canvas-creator { width: var(--gc-size-260); max-height: calc(100vh - 2 * var(--gc-size-12)); overflow: auto; padding: var(--gc-size-12); }
.node-canvas-creator input { width: 100%; padding: var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); }
.node-canvas-creator section button { display: block; width: 100%; padding: var(--gc-size-6); text-align: left; }
.node-canvas-selection { position: absolute; border: var(--gc-size-1) solid var(--gc-ac); background: var(--gc-acbg); pointer-events: none; }
.node-canvas-edge-delete { position: absolute; display: grid; place-items: center; width: var(--gc-size-24); height: var(--gc-size-24); border-radius: 50%; background: var(--gc-elev); border: var(--gc-size-1) solid var(--gc-ac); transform: translate(-50%, -50%); }
.node-canvas-view .node-canvas-card { cursor: default; }
.node-canvas-checkpoint { grid-column: 1 / -1; display: flex; gap: var(--gc-size-4); align-self: end; }
.node-canvas-checkpoint button { font-size: var(--gc-size-10); padding: var(--gc-size-2) var(--gc-size-4); }
</style>
