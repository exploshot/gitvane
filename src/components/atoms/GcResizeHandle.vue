<script setup lang="ts">
import { ref } from 'vue'

import { REPO_LAYOUT, RESIZE_HANDLE_GUTTER_TOKEN } from '@/constants/repositoryWorkbench'

const props = withDefaults(defineProps<{
  modelValue: number; min: number; max: number; label: string
  axis?: 'x' | 'y'; direction?: 1 | -1
}>(), { axis: 'x', direction: 1 })
const emit = defineEmits<{ 'update:modelValue': [value: number] }>()
const drag = ref<{ id: number; coordinate: number; size: number } | null>(null)
function update(value: number): void { emit('update:modelValue', Math.max(Math.ceil(props.min), Math.min(Math.floor(props.max), Math.round(value)))) }
function start(event: PointerEvent): void {
  if (event.button !== 0 || !(event.currentTarget instanceof HTMLElement)) return
  event.preventDefault()
  drag.value = { id: event.pointerId, coordinate: props.axis === 'x' ? event.clientX : event.clientY, size: props.modelValue }
  event.currentTarget.setPointerCapture(event.pointerId)
}
function move(event: PointerEvent): void {
  if (drag.value === null || drag.value.id !== event.pointerId) return
  update(drag.value.size + ((props.axis === 'x' ? event.clientX : event.clientY) - drag.value.coordinate) * props.direction)
}
function stop(): void { drag.value = null }
const gutter = `var(${RESIZE_HANDLE_GUTTER_TOKEN})`
function key(event: KeyboardEvent): void {
  const negative = props.axis === 'x' ? 'ArrowLeft' : 'ArrowUp'
  const positive = props.axis === 'x' ? 'ArrowRight' : 'ArrowDown'
  if (![negative, positive, 'Home', 'End'].includes(event.key)) return
  event.preventDefault()
  if (event.key === 'Home') update(props.min)
  else if (event.key === 'End') update(props.max)
  else update(props.modelValue + (event.key === positive ? 1 : -1) * props.direction * REPO_LAYOUT.resizeStep)
}
</script>

<template>
  <div role="separator" tabindex="0" :aria-label="label" :aria-orientation="axis === 'x' ? 'vertical' : 'horizontal'"
    :aria-valuenow="Math.round(modelValue)" :aria-valuemin="min" :aria-valuemax="max"
    class="gc-resize-handle" :class="{ horizontal: axis === 'y', dragging: drag !== null }"
    :style="{ [axis === 'x' ? 'width' : 'height']: gutter }"
    @pointerdown="start" @pointermove="move" @pointerup="stop" @pointercancel="stop" @lostpointercapture="stop" @keydown="key"
  />
</template>

<style scoped>
.gc-resize-handle { flex: none; position: relative; background: transparent; cursor: col-resize; touch-action: none; z-index: 2; }
.gc-resize-handle::before { content: ''; position: absolute; top: 0; bottom: 0; left: 50%; width: var(--gc-size-2); transform: translateX(-50%); background: var(--gc-bd); }
.gc-resize-handle.horizontal { width: 100%; cursor: row-resize; }
.gc-resize-handle.horizontal::before { top: 50%; bottom: auto; left: 0; right: 0; width: auto; height: var(--gc-size-2); transform: translateY(-50%); }
.gc-resize-handle:hover::before, .gc-resize-handle:focus-visible::before, .gc-resize-handle.dragging::before { background: var(--gc-ac); }
.gc-resize-handle:focus-visible { outline: none; }
</style>
