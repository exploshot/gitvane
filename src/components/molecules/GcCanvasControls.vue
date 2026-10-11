<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { CANVAS_ARIA, CANVAS_ICONS } from '@/constants/canvas'

withDefaults(defineProps<{ zoomPercent: number; autoLayout?: boolean; autoLayoutLabel?: string; addNode?: boolean; addNodeLabel?: string; minimap?: boolean; minimapOpen?: boolean }>(), { autoLayout: false, autoLayoutLabel: '', addNode: false, addNodeLabel: '', minimap: false, minimapOpen: false })
const emit = defineEmits<{ zoomOut: []; zoomIn: []; fit: []; layout: []; addNode: []; toggleMinimap: [] }>()
</script>

<template>
  <div class="canvas-controls" role="group" :aria-label="CANVAS_ARIA.zoomPercent(zoomPercent)">
    <GcButton v-if="addNode" size="sm" variant="ghost" class="canvas-control" :aria-label="addNodeLabel" :title="addNodeLabel" data-ui="flow.add-node" @click="emit('addNode')"><GcIcon :name="CANVAS_ICONS.addNode" size="branch" /></GcButton>
    <GcButton size="sm" variant="ghost" class="canvas-control" :aria-label="CANVAS_ARIA.zoomOut" :title="CANVAS_ARIA.zoomOut" @click="emit('zoomOut')"><GcIcon :name="CANVAS_ICONS.zoomOut" size="branch" /></GcButton>
    <GcButton size="sm" variant="ghost" class="canvas-control" :aria-label="CANVAS_ARIA.zoomToFit" :title="CANVAS_ARIA.zoomToFit" @click="emit('fit')"><GcIcon :name="CANVAS_ICONS.fit" size="branch" /></GcButton>
    <GcButton size="sm" variant="ghost" class="canvas-control" :aria-label="CANVAS_ARIA.zoomIn" :title="CANVAS_ARIA.zoomIn" @click="emit('zoomIn')"><GcIcon :name="CANVAS_ICONS.zoomIn" size="branch" /></GcButton>
    <GcButton v-if="minimap" size="sm" variant="ghost" class="canvas-control" :aria-label="CANVAS_ARIA.minimapToggle" :title="CANVAS_ARIA.minimapToggle" :aria-expanded="minimapOpen" @click="emit('toggleMinimap')"><GcIcon :name="CANVAS_ICONS.minimap" size="branch" /></GcButton>
    <GcButton v-if="autoLayout" size="sm" variant="ghost" class="canvas-control" :aria-label="autoLayoutLabel" :title="autoLayoutLabel" @click="emit('layout')"><GcIcon :name="CANVAS_ICONS.autoLayout" size="branch" /></GcButton>
  </div>
</template>

<style scoped>
.canvas-controls { display: inline-flex; gap: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-review-overlay-radius, var(--gc-size-8)); background: var(--gc-review-overlay-bg, var(--gc-elev)); padding: var(--gc-size-2); pointer-events: auto; }
.canvas-controls button { min-height: var(--gc-review-node-chrome-size, var(--gc-size-32)); }
.canvas-controls .canvas-control { width: var(--gc-size-32); padding-inline: 0; }
.canvas-controls button:hover { background: var(--gc-elev2); color: var(--gc-tx); }
.canvas-controls button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
</style>
