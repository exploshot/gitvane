<script setup lang="ts">
import { computed, ref } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import {
  REVIEW_CANVAS_MAX_RENDERED_NODES,
  REVIEW_CANVAS_MINIMAP,
  REVIEW_CANVAS_MINIMAP_DOT_PX,
} from '@/constants/reviewCanvas'
import { REVIEW_CANVAS_ARIA, REVIEW_CANVAS_ICONS, REVIEW_PRIORITY_ORDER } from '@/constants/reviewAnalysis'
import type { ReviewCanvasMinimapNode } from '@/composables/useReviewConstellationLayout'
import type { ReviewCanvasPoint, ReviewCanvasRect } from '@/composables/useReviewCanvasViewport'

interface MinimapDot {
  key: string
  x: number
  y: number
  priority: ReviewCanvasMinimapNode['priority']
}

const props = defineProps<{
  nodes: readonly ReviewCanvasMinimapNode[]
  contentWidth: number
  contentHeight: number
  visibleRect: ReviewCanvasRect
}>()
const emit = defineEmits<{ center: [point: ReviewCanvasPoint] }>()

const open = ref(true)
const surface = ref<SVGSVGElement | null>(null)

const scale = computed(() => {
  const horizontal = props.contentWidth > 0 ? REVIEW_CANVAS_MINIMAP.width / props.contentWidth : 0
  const vertical = props.contentHeight > 0 ? REVIEW_CANVAS_MINIMAP.height / props.contentHeight : 0
  const fitted = Math.min(horizontal, vertical)
  return fitted > 0 ? fitted : 0
})

const dots = computed<readonly MinimapDot[]>(() => {
  const factor = scale.value
  if (factor === 0) return []
  const buckets = new Map<string, MinimapDot>()
  for (const node of props.nodes) {
    const x = Math.round((node.x + node.width / 2) * factor / REVIEW_CANVAS_MINIMAP_DOT_PX) * REVIEW_CANVAS_MINIMAP_DOT_PX
    const y = Math.round((node.y + node.height / 2) * factor / REVIEW_CANVAS_MINIMAP_DOT_PX) * REVIEW_CANVAS_MINIMAP_DOT_PX
    const key = `${x}:${y}`
    const current = buckets.get(key)
    if (current === undefined || REVIEW_PRIORITY_ORDER.indexOf(node.priority) < REVIEW_PRIORITY_ORDER.indexOf(current.priority)) {
      buckets.set(key, { key, x, y, priority: node.priority })
    }
  }
  const all = [...buckets.values()]
  if (all.length <= REVIEW_CANVAS_MAX_RENDERED_NODES) return all
  return all
    .sort((left, right) => REVIEW_PRIORITY_ORDER.indexOf(left.priority) - REVIEW_PRIORITY_ORDER.indexOf(right.priority))
    .slice(0, REVIEW_CANVAS_MAX_RENDERED_NODES)
})

const viewportBox = computed(() => ({
  x: props.visibleRect.left * scale.value,
  y: props.visibleRect.top * scale.value,
  width: props.visibleRect.width * scale.value,
  height: props.visibleRect.height * scale.value,
}))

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
  <div class="review-canvas-minimap" data-review-canvas-no-pan>
    <button
      type="button"
      class="review-canvas-minimap-toggle"
      :aria-label="REVIEW_CANVAS_ARIA.minimapToggle"
      :aria-expanded="open"
      @click="open = !open"
    >
      <GcIcon :name="REVIEW_CANVAS_ICONS.minimap" size="control" />
    </button>
    <svg
      v-show="open"
      ref="surface"
      class="review-canvas-minimap-surface"
      aria-hidden="true"
      :width="REVIEW_CANVAS_MINIMAP.width"
      :height="REVIEW_CANVAS_MINIMAP.height"
      :viewBox="`0 0 ${REVIEW_CANVAS_MINIMAP.width} ${REVIEW_CANVAS_MINIMAP.height}`"
      @pointerdown="onPointerDown"
      @pointermove="onPointerMove"
    >
      <rect
        v-for="dot in dots"
        :key="dot.key"
        :class="`minimap-dot-${dot.priority}`"
        :x="dot.x"
        :y="dot.y"
        :width="REVIEW_CANVAS_MINIMAP_DOT_PX"
        :height="REVIEW_CANVAS_MINIMAP_DOT_PX"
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
.review-canvas-minimap {
  display: grid;
  justify-items: end;
  gap: var(--gc-size-4);
  pointer-events: auto;
}
.review-canvas-minimap-toggle {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: var(--gc-review-node-chrome-size);
  height: var(--gc-review-node-chrome-size);
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius);
  background: var(--gc-review-overlay-bg);
  color: var(--gc-tx2);
  cursor: pointer;
}
.review-canvas-minimap-toggle:hover { color: var(--gc-tx); }
.review-canvas-minimap-toggle:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-canvas-minimap-surface {
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius);
  background: var(--gc-review-overlay-bg);
  cursor: crosshair;
  touch-action: none;
}
.minimap-dot-primary { fill: var(--gc-review-primary); }
.minimap-dot-secondary { fill: var(--gc-review-secondary); }
.minimap-dot-skim { fill: var(--gc-review-skim); }
.minimap-viewport {
  fill: none;
  stroke: var(--gc-review-minimap-viewport);
  stroke-width: var(--gc-size-1);
}
</style>
