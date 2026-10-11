<script setup lang="ts">
import { CANVAS_EDGE_LABEL } from '@/constants/canvas'

defineProps<{ text: string; x: number; y: number; width: number; height: number }>()
</script>

<template>
  <span class="canvas-edge-label" :style="{ left: `${x}px`, top: `${y}px`, width: `${width}px`,
    height: `${height}px`, borderRadius: `${CANVAS_EDGE_LABEL.radius}px` }">{{ text }}</span>
</template>

<style scoped>
.canvas-edge-label { position: absolute; display: flex; align-items: center; justify-content: center; box-sizing: border-box; transform: translate(-50%, -50%); border: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-elev); color: var(--gc-tx2); font-family: monospace; font-size: var(--gc-size-11); line-height: var(--gc-size-14); white-space: nowrap; pointer-events: none; }
</style>
