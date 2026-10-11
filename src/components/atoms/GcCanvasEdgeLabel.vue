<script setup lang="ts">
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'
const props = defineProps<{ x: number; y: number; label: string }>()
const width = () => props.label.length * CANVAS_EDGE_LABEL.characterWidth + CANVAS_EDGE_LABEL.padding
</script>

<template>
  <g class="canvas-edge-label" :transform="`translate(${x}, ${y})`">
    <rect :x="-width() / 2" :y="-CANVAS_EDGE_LABEL.height / 2" :width="width()" :height="CANVAS_EDGE_LABEL.height" :rx="CANVAS_EDGE_LABEL.radius" />
    <text text-anchor="middle" dominant-baseline="central">{{ label }}</text>
  </g>
</template>

<style scoped>
.canvas-edge-label { pointer-events: none; }
.canvas-edge-label rect { fill: var(--gc-elev); stroke: var(--gc-bd); stroke-width: var(--gc-size-1); }
.canvas-edge-label text { fill: var(--gc-tx2); font-size: var(--gc-size-11); font-weight: 600; }
</style>
