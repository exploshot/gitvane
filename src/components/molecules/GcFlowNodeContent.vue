<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import { FLOW_COPY } from '@/constants/flows'
import type { IconName } from '@/constants/shell'
import type { NodeCanvasNode } from '@/types/nodeCanvas'

defineProps<{ node: NodeCanvasNode; view: boolean }>()
const STATE_ICONS: Record<NodeCanvasNode['state'], IconName> = {
  idle: 'agents', queued: 'clock', running: 'spinner', waiting: 'warning',
  done: 'check', failed: 'failed', attention: 'warning',
}
</script>

<template>
  <span class="node-canvas-icon"><GcIcon :name="node.run ? STATE_ICONS[node.state] : 'agents'" size="row" /></span>
  <strong>{{ node.label }}</strong>
  <small>{{ node.subtitle }}</small>
  <span v-if="view && node.state !== 'idle'" class="node-canvas-state" :class="[node.state, { checkpoint: node.run?.checkpoint }]" :data-state="node.state" :title="node.run?.status ?? FLOW_COPY.canvasStates[node.state]">
    <span class="node-canvas-state-label">{{ node.run?.status ?? FLOW_COPY.canvasStates[node.state] }}</span>
    <span v-if="node.run?.attempts" data-ui="flow.node-attempts">{{ node.run.attempts }}</span>
    <span v-if="node.run?.duration" data-ui="flow.node-duration">{{ node.run.duration }}</span>
  </span>
</template>

<style scoped>
.node-canvas-icon { grid-row: 1 / 3; display: grid; place-items: center; width: var(--gc-size-20); height: var(--gc-size-20); border-radius: var(--gc-size-6); background: var(--gc-acbg); color: var(--gc-ac2); }
strong { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; line-height: 1.2; font-size: var(--flow-node-title-size); }
small { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.node-canvas-state { position: absolute; left: var(--gc-size-12); right: var(--gc-size-6); bottom: var(--gc-size-6); display: flex; gap: var(--gc-size-4); color: var(--gc-tx3); font-size: var(--gc-size-10); line-height: 1; }
.node-canvas-state-label { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.node-canvas-state [data-ui] { flex: none; }
.node-canvas-state.done { color: var(--gc-green); }
.node-canvas-state.failed, .node-canvas-state.attention { color: var(--gc-red); }
.node-canvas-state.running, .node-canvas-state.waiting { color: var(--gc-amber); }
.node-canvas-state.checkpoint { bottom: calc(var(--flow-checkpoint-height) + var(--gc-size-6)); }
</style>
