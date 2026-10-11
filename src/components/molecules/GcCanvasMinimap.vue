<script setup lang="ts">
import GcBareButton from '@/components/atoms/GcBareButton.vue'
import { computed, ref } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { CANVAS_ARIA, CANVAS_ICONS, CANVAS_MINIMAP, CANVAS_MINIMAP_PRIORITY } from '@/constants/canvas'
import type { CanvasPoint, CanvasRect } from '@/composables/useCanvasViewport'

interface CanvasMinimapNode { id: string; x: number; y: number; width: number; height: number; priority: 'primary' | 'secondary' | 'skim' }

interface MinimapDot {
  key: string
  x: number
  y: number
  width: number
  height: number
  selected: boolean
  priority: CanvasMinimapNode['priority']
}

const props = withDefaults(defineProps<{
  selectedId?: string | null
  nodes: readonly CanvasMinimapNode[]
  contentWidth: number
  contentHeight: number
  visibleRect: CanvasRect
}>(), { selectedId: null })
const emit = defineEmits<{ center: [point: CanvasPoint] }>()

const open = ref(true)
const surface = ref<SVGSVGElement | null>(null)

const scale = computed(() => {
  const horizontal = props.contentWidth > 0 ? CANVAS_MINIMAP.width / props.contentWidth : 0
  const vertical = props.contentHeight > 0 ? CANVAS_MINIMAP.height / props.contentHeight : 0
  const fitted = Math.min(horizontal, vertical)
  return fitted > 0 ? fitted : 0
})

const dots = computed<readonly MinimapDot[]>(() => {
  const factor = scale.value
  if (factor === 0) return []
  const buckets = new Map<string, MinimapDot>()
  for (const node of props.nodes) {
    const x = Math.round((node.x + node.width / 2) * factor / CANVAS_MINIMAP.dotSize) * CANVAS_MINIMAP.dotSize
    const y = Math.round((node.y + node.height / 2) * factor / CANVAS_MINIMAP.dotSize) * CANVAS_MINIMAP.dotSize
    const key = `${x}:${y}`
    const current = buckets.get(key)
    if (current === undefined || node.id === props.selectedId
      || !current.selected && CANVAS_MINIMAP_PRIORITY.indexOf(node.priority) < CANVAS_MINIMAP_PRIORITY.indexOf(current.priority)) {
      buckets.set(key, { key, x: node.x * factor, y: node.y * factor,
        width: Math.max(CANVAS_MINIMAP.dotSize, node.width * factor),
        height: Math.max(CANVAS_MINIMAP.dotSize, node.height * factor),
        selected: node.id === props.selectedId, priority: node.priority })
    }
  }
  const all = [...buckets.values()]
  if (all.length <= CANVAS_MINIMAP.maxNodes) return all
  return all
    .sort((left, right) => Number(right.selected) - Number(left.selected) || CANVAS_MINIMAP_PRIORITY.indexOf(left.priority) - CANVAS_MINIMAP_PRIORITY.indexOf(right.priority))
    .slice(0, CANVAS_MINIMAP.maxNodes)
})

const viewportBox = computed(() => {
  const left = Math.max(0, props.visibleRect.left)
  const top = Math.max(0, props.visibleRect.top)
  const right = Math.min(props.contentWidth, props.visibleRect.left + props.visibleRect.width)
  const bottom = Math.min(props.contentHeight, props.visibleRect.top + props.visibleRect.height)
  return { x: left * scale.value, y: top * scale.value,
    width: Math.max(0, right - left) * scale.value, height: Math.max(0, bottom - top) * scale.value }
})

function centerFromEvent(event: PointerEvent): void {
  const element = surface.value
  if (element === null || scale.value === 0) return
  const bounds = element.getBoundingClientRect()
  emit('center', {
    x: (event.clientX - bounds.left) / scale.value,
    y: (event.clientY - bounds.top) / scale.value,
  })
}
function onPointerDown(event: PointerEvent): void {
  if (event.currentTarget instanceof SVGElement) event.currentTarget.setPointerCapture(event.pointerId)
  centerFromEvent(event)
}
function onPointerMove(event: PointerEvent): void {
  if (event.buttons === 0) return
  centerFromEvent(event)
}
</script>

<template>
  <div class="canvas-minimap" data-canvas-no-pan>
    <GcBareButton
      type="button"
      class="canvas-minimap-toggle"
      :aria-label="CANVAS_ARIA.minimapToggle"
      :aria-expanded="open"
      @click="open = !open"
    >
      <GcIcon :name="CANVAS_ICONS.minimap" size="control" />
    </GcBareButton>
    <svg
      v-show="open"
      ref="surface"
      class="canvas-minimap-surface"
      aria-hidden="true"
      :width="CANVAS_MINIMAP.width"
      :height="CANVAS_MINIMAP.height"
      :viewBox="`0 0 ${CANVAS_MINIMAP.width} ${CANVAS_MINIMAP.height}`"
      @pointerdown="onPointerDown"
      @pointermove="onPointerMove"
    >
      <rect
        v-for="dot in dots"
        :key="dot.key"
        :class="[`minimap-dot-${dot.priority}`, { selected: dot.selected }]"
        :x="dot.x"
        :y="dot.y"
        :width="dot.width"
        :height="dot.height"
      />
      <rect
        class="minimap-viewport"
        data-minimap-viewport
        :x="viewportBox.x"
        :y="viewportBox.y"
        :width="viewportBox.width"
        :height="viewportBox.height"
      />
    </svg>
  </div>
</template>

<style scoped>
.canvas-minimap {
  display: grid;
  justify-items: end;
  gap: var(--gc-size-4);
  pointer-events: auto;
}
.canvas-minimap-toggle {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: var(--gc-review-node-chrome-size, var(--gc-size-32));
  height: var(--gc-review-node-chrome-size, var(--gc-size-32));
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius, var(--gc-size-8));
  background: var(--gc-review-overlay-bg, var(--gc-elev));
  color: var(--gc-tx2);
  cursor: pointer;
}
.canvas-minimap-toggle:hover { color: var(--gc-tx); }
.canvas-minimap-toggle:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.canvas-minimap-surface {
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius, var(--gc-size-8));
  background: var(--gc-review-overlay-bg, var(--gc-elev));
  cursor: crosshair;
  touch-action: none;
}
.minimap-dot-primary { fill: var(--gc-review-primary, var(--gc-ac)); }
.minimap-dot-secondary { fill: var(--gc-review-secondary, var(--gc-tx2)); }
.minimap-dot-skim { fill: var(--gc-review-skim, var(--gc-tx3)); }
.selected { fill: var(--gc-ac); stroke: var(--gc-ac2); }
.minimap-viewport {
  fill: none;
  stroke: var(--gc-review-minimap-viewport, var(--gc-ac2));
  stroke-width: var(--gc-size-1);
}
</style>
