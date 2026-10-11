<script setup lang="ts">
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { CANVAS_ARIA, CANVAS_ICONS } from '@/constants/canvas'

withDefaults(defineProps<{ zoomPercent: number; autoLayout?: boolean; autoLayoutLabel?: string; addNode?: boolean; addNodeLabel?: string; minimap?: boolean; minimapOpen?: boolean }>(), { autoLayout: false, autoLayoutLabel: '', addNode: false, addNodeLabel: '', minimap: false, minimapOpen: false })
const emit = defineEmits<{ zoomOut: []; zoomIn: []; fit: []; layout: []; addNode: []; toggleMinimap: [] }>()
</script>

<template>
  <div class="canvas-controls" role="group" :aria-label="CANVAS_ARIA.zoomPercent(zoomPercent)">
    <GcButton v-if="addNode" size="sm" class="whitespace-nowrap" data-ui="flow.add-node" @click="emit('addNode')">{{ addNodeLabel }}</GcButton>
    <GcIconButton :label="CANVAS_ARIA.zoomOut" :icon="CANVAS_ICONS.zoomOut" @click="emit('zoomOut')" />
    <GcIconButton :label="CANVAS_ARIA.zoomToFit" :icon="CANVAS_ICONS.fit" @click="emit('fit')" />
    <GcIconButton :label="CANVAS_ARIA.zoomIn" :icon="CANVAS_ICONS.zoomIn" @click="emit('zoomIn')" />
    <GcIconButton v-if="minimap" :label="CANVAS_ARIA.minimapToggle" :icon="CANVAS_ICONS.minimap"
      :aria-expanded="minimapOpen" @click="emit('toggleMinimap')" />
    <GcButton v-if="autoLayout" size="sm" class="whitespace-nowrap" :aria-label="autoLayoutLabel" @click="emit('layout')">{{ autoLayoutLabel }}</GcButton>
  </div>
</template>

<style scoped>
.canvas-controls { display: inline-flex; gap: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-review-overlay-radius, var(--gc-size-8)); background: var(--gc-review-overlay-bg, var(--gc-elev)); padding: var(--gc-size-2); pointer-events: auto; }
.canvas-controls button { min-height: var(--gc-review-node-chrome-size, var(--gc-size-32)); }
.canvas-controls button:hover { background: var(--gc-elev2); color: var(--gc-tx); }
.canvas-controls button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
</style>
