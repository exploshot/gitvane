<script setup lang="ts">
defineProps<{ d: string; stroke?: string; width?: string }>()
</script>

<template>
  <path :d="d" class="canvas-edge-path" :style="{ stroke, strokeWidth: width }" />
</template>

<style scoped>
.canvas-edge-path { fill: none; stroke: var(--gc-bd); stroke-width: var(--gc-size-2); pointer-events: none; }
.canvas-edge-path.taken { stroke: var(--gc-ac); stroke-width: var(--gc-size-3); }
.canvas-edge-path.selected, .canvas-edge-path.draft { stroke: var(--gc-ac2); }
.canvas-edge-path.invalid { stroke: var(--gc-red); }
</style>
