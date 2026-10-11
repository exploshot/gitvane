<script setup lang="ts">
import GcBareButton from '@/components/atoms/GcBareButton.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { CANVAS_ARIA, CANVAS_ICONS } from '@/constants/canvas'

withDefaults(defineProps<{ zoomPercent: number; autoLayout?: boolean; autoLayoutLabel?: string }>(), { autoLayout: false, autoLayoutLabel: '' })
const emit = defineEmits<{ zoomOut: []; zoomIn: []; fit: []; layout: [] }>()
</script>

<template>
  <div class="canvas-controls" role="group" :aria-label="CANVAS_ARIA.zoomPercent(zoomPercent)">
    <GcBareButton type="button" :aria-label="CANVAS_ARIA.zoomOut" @click="emit('zoomOut')"><GcIcon :name="CANVAS_ICONS.zoomOut" size="control" /></GcBareButton>
    <GcBareButton type="button" :aria-label="CANVAS_ARIA.zoomToFit" @click="emit('fit')"><GcIcon :name="CANVAS_ICONS.fit" size="control" /></GcBareButton>
    <GcBareButton type="button" :aria-label="CANVAS_ARIA.zoomIn" @click="emit('zoomIn')"><GcIcon :name="CANVAS_ICONS.zoomIn" size="control" /></GcBareButton>
    <GcButton v-if="autoLayout" size="row" :aria-label="autoLayoutLabel" @click="emit('layout')">{{ autoLayoutLabel }}</GcButton>
  </div>
</template>

<style scoped>
.canvas-controls { display: inline-flex; gap: var(--gc-size-2); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-review-overlay-radius, var(--gc-size-8)); background: var(--gc-review-overlay-bg, var(--gc-elev)); padding: var(--gc-size-2); pointer-events: auto; }
.canvas-controls button { display: inline-flex; align-items: center; justify-content: center; width: var(--gc-review-node-chrome-size, var(--gc-size-32)); height: var(--gc-review-node-chrome-size, var(--gc-size-32)); border-radius: var(--gc-size-6); color: var(--gc-tx2); cursor: pointer; }
.canvas-controls button:hover { background: var(--gc-elev2); color: var(--gc-tx); }
.canvas-controls button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
</style>
