<script setup lang="ts">
import { getCurrentWindow } from '@tauri-apps/api/window'
import { describeWindowChromeFailure, usesLinuxWindowChrome } from '@/composables/useWindowChrome'
import { PRIMARY_POINTER_BUTTON, WINDOW_RESIZE_EDGES } from '@/constants/windowChrome'

const enabled = usesLinuxWindowChrome()
const emit = defineEmits<{ failure: [detail: { edge: typeof WINDOW_RESIZE_EDGES[number]; message: string; retry: () => Promise<void> }]; success: [edge: typeof WINDOW_RESIZE_EDGES[number]] }>()
async function startResize(edge: typeof WINDOW_RESIZE_EDGES[number]): Promise<void> {
  try {
    await getCurrentWindow().startResizeDragging(edge)
    emit('success', edge)
  } catch (cause) {
    emit('failure', { edge, message: describeWindowChromeFailure(cause), retry: () => startResize(edge) })
  }
}
async function resize(event: PointerEvent, edge: typeof WINDOW_RESIZE_EDGES[number]): Promise<void> {
  if (event.button !== PRIMARY_POINTER_BUTTON) return
  event.preventDefault()
  await startResize(edge)
}
</script>

<template>
  <template v-if="enabled">
    <div v-for="edge in WINDOW_RESIZE_EDGES" :key="edge" class="window-resize" :class="edge" aria-hidden="true" @pointerdown="resize($event, edge)" />
  </template>
</template>

<style scoped>
.window-resize { --gc-window-resize-layer: 100; position: fixed; z-index: var(--gc-window-resize-layer); touch-action: none; }
.North, .South { left: var(--gc-size-8); right: var(--gc-size-8); height: var(--gc-size-4); cursor: ns-resize; }
.East, .West { top: var(--gc-size-8); bottom: var(--gc-size-8); width: var(--gc-size-4); cursor: ew-resize; }
.North, .NorthEast, .NorthWest { top: 0; }
.South, .SouthEast, .SouthWest { bottom: 0; }
.East, .NorthEast, .SouthEast { right: 0; }
.West, .NorthWest, .SouthWest { left: 0; }
.NorthEast, .NorthWest, .SouthEast, .SouthWest { width: var(--gc-size-8); height: var(--gc-size-8); }
.NorthEast, .SouthWest { cursor: nesw-resize; }
.NorthWest, .SouthEast { cursor: nwse-resize; }
</style>
