<script setup lang="ts">
import { ref } from 'vue'

import { REVIEW_DETAIL_PANE_COPY, REVIEW_DETAIL_PANE_SPLITTER_SHIFT_STEP_PX, REVIEW_DETAIL_PANE_SPLITTER_STEP_PX } from '@/constants/reviewDetailPane'

const props = withDefaults(defineProps<{
  width: number
  min: number
  max: number
  defaultWidth: number
  disabled?: boolean
  controls?: string
}>(), { disabled: false, controls: undefined })

const emit = defineEmits<{ 'update:width': [value: number]; toggleCollapsed: [] }>()

function clamp(value: number): number {
  return Math.min(Math.max(value, props.min), props.max)
}

const dragPointerId = ref<number | null>(null)
const dragOrigin = ref({ clientX: 0, width: 0 })

function onPointerDown(event: PointerEvent): void {
  if (props.disabled || event.button !== 0 || !(event.currentTarget instanceof HTMLElement)) return
  event.preventDefault()
  dragPointerId.value = event.pointerId
  dragOrigin.value = { clientX: event.clientX, width: props.width }
  event.currentTarget.setPointerCapture(event.pointerId)
}

function onPointerMove(event: PointerEvent): void {
  if (dragPointerId.value !== event.pointerId) return
  emit('update:width', clamp(Math.round(dragOrigin.value.width + dragOrigin.value.clientX - event.clientX)))
}

function onPointerUp(event: PointerEvent): void {
  if (dragPointerId.value !== event.pointerId) return
  dragPointerId.value = null
}

function onDoubleClick(): void {
  if (props.disabled) return
  emit('update:width', clamp(props.defaultWidth))
}

function onKeydown(event: KeyboardEvent): void {
  if (props.disabled) return
  if (event.key === 'Enter' || event.key === ' ') {
    event.preventDefault()
    emit('toggleCollapsed')
    return
  }
  const step = event.shiftKey ? REVIEW_DETAIL_PANE_SPLITTER_SHIFT_STEP_PX : REVIEW_DETAIL_PANE_SPLITTER_STEP_PX
  if (event.key === 'ArrowLeft') { event.preventDefault(); emit('update:width', clamp(props.width - step)) }
  else if (event.key === 'ArrowRight') { event.preventDefault(); emit('update:width', clamp(props.width + step)) }
  else if (event.key === 'Home') { event.preventDefault(); emit('update:width', props.min) }
  else if (event.key === 'End') { event.preventDefault(); emit('update:width', props.max) }
}
</script>

<template>
  <div
    role="separator"
    tabindex="0"
    aria-orientation="vertical"
    :aria-valuenow="Math.round(width)"
    :aria-valuemin="min"
    :aria-valuemax="max"
    :aria-label="REVIEW_DETAIL_PANE_COPY.splitterLabel"
    :aria-controls="controls"
    :aria-disabled="disabled"
    class="pane-splitter"
    :class="{ dragging: dragPointerId !== null }"
    @pointerdown="onPointerDown"
    @pointermove="onPointerMove"
    @pointerup="onPointerUp"
    @pointercancel="onPointerUp"
    @lostpointercapture="onPointerUp"
    @dblclick="onDoubleClick"
    @keydown="onKeydown"
  />
</template>

<style scoped>
.pane-splitter { position: relative; flex: none; width: var(--gc-review-splitter-width); cursor: col-resize; touch-action: none; }
.pane-splitter::before {
  content: '';
  position: absolute;
  inset: 0;
  left: 50%;
  width: var(--gc-review-splitter-hit);
  transform: translateX(-50%);
}
.pane-splitter::after {
  content: '';
  position: absolute;
  top: 0;
  bottom: 0;
  left: 50%;
  width: var(--gc-size-1);
  transform: translateX(-50%);
  background: var(--gc-bd);
}
.pane-splitter:hover::after, .pane-splitter:focus-visible::after, .pane-splitter.dragging::after { background: var(--gc-ac); }
.pane-splitter:focus-visible { outline: none; }
.pane-splitter[aria-disabled="true"] { pointer-events: none; opacity: var(--gc-dimmed); }
</style>
