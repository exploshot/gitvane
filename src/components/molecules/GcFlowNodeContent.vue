<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { NodeCanvasNode } from '@/types/nodeCanvas'

defineProps<{ node: NodeCanvasNode; view: boolean }>()
</script>

<template>
  <span class="node-canvas-icon"><GcIcon name="agents" size="row" /></span>
  <strong>{{ node.label }}</strong>
  <small>{{ node.subtitle }}</small>
  <span v-if="view && node.state !== 'idle'" class="node-canvas-state" :class="node.state">{{ node.state }}</span>
</template>

<style scoped>
.node-canvas-icon { grid-row: 1 / 3; display: grid; place-items: center; width: var(--gc-size-20); height: var(--gc-size-20); border-radius: var(--gc-size-6); background: var(--gc-acbg); color: var(--gc-ac2); }
strong { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; line-height: 1.2; font-size: var(--flow-node-title-size); }
small { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.node-canvas-state { position: absolute; left: var(--gc-size-12); bottom: var(--gc-size-6); color: var(--gc-tx3); font-size: var(--gc-size-10); line-height: 1; }
.node-canvas-state.done { color: var(--gc-green); }
.node-canvas-state.failed, .node-canvas-state.attention { color: var(--gc-red); }
.node-canvas-state.running, .node-canvas-state.waiting { color: var(--gc-amber); }
</style>
