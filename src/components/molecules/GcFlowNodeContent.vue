<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import type { NodeCanvasNode } from '@/types/nodeCanvas'

defineProps<{ node: NodeCanvasNode; view: boolean }>()
</script>

<template>
  <span class="node-canvas-icon"><GcIcon name="agents" size="row" /></span>
  <strong>{{ node.label }}</strong>
  <small>{{ node.subtitle }}<span v-if="node.attemptLabel"> · {{ node.attemptLabel }}</span><span v-if="node.durationLabel"> · {{ node.durationLabel }}</span></small>
  <GcStatusPill v-if="view" class="node-canvas-status" :tone="node.state === 'done' ? 'passed' : node.state === 'failed' || node.state === 'attention' ? 'failed' : node.state === 'running' || node.state === 'waiting' ? 'running' : 'neutral'" :label="node.state"><GcIcon :name="node.state === 'done' ? 'check' : node.state === 'failed' ? 'failed' : node.state === 'attention' ? 'warning' : 'clock'" size="chip" /></GcStatusPill>
</template>

<style scoped>
.node-canvas-icon { grid-row: 1 / 3; display: grid; place-items: center; width: var(--gc-size-28); height: var(--gc-size-28); border-radius: var(--gc-size-6); background: var(--gc-acbg); color: var(--gc-ac2); }
strong { min-width: 0; overflow-wrap: anywhere; line-height: 1.2; font-size: var(--gc-size-13); }
small { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.node-canvas-status { position: absolute; right: var(--gc-size-8); bottom: var(--gc-size-4); color: var(--gc-ac2); }
</style>
