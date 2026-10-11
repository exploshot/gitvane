<script setup lang="ts">
import { getCurrentWindow } from '@tauri-apps/api/window'
import { ref, watch } from 'vue'
import { describeWindowChromeFailure, usesLinuxWindowChrome } from '@/composables/useWindowChrome'
import { PRIMARY_POINTER_BUTTON, WINDOW_CHROME_COPY, WINDOW_RESIZE_EDGES } from '@/constants/windowChrome'
import { useMessagesStore } from '@/stores/messages'

const enabled = usesLinuxWindowChrome()
const error = ref<string | null>(null)
const messages = useMessagesStore()
watch(error, failure => {
  if (failure) messages.add({ key: `window:${failure}`, severity: 'error', source: WINDOW_CHROME_COPY.controls, text: failure })
})
async function resize(event: PointerEvent, edge: typeof WINDOW_RESIZE_EDGES[number]): Promise<void> {
  if (event.button !== PRIMARY_POINTER_BUTTON) return
  event.preventDefault()
  error.value = null
  try { await getCurrentWindow().startResizeDragging(edge) } catch (cause) {
    error.value = describeWindowChromeFailure(cause)
  }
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
