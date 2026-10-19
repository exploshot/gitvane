<script setup lang="ts">
import GcWindowResizeHandles from '@/components/atoms/GcWindowResizeHandles.vue'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import type { WINDOW_RESIZE_EDGES } from '@/constants/windowChrome'

withDefaults(defineProps<{ edgeToEdge?: boolean }>(), { edgeToEdge: false })
const emit = defineEmits<{ windowFailure: [detail: { edge: typeof WINDOW_RESIZE_EDGES[number]; message: string; retry: () => Promise<void> }]; windowSuccess: [edge: typeof WINDOW_RESIZE_EDGES[number]] }>()
</script>

<template>
  <div class="app-shell bg-bg text-tx">
    <div class="shell-titlebar" :class="{ 'shell-macos': reservesMacOsChromeInset() }" data-tauri-drag-region><slot name="topbar" /></div>
    <div class="shell-layout">
      <div class="shell-rail w-gc-72"><slot name="rail" /></div>
      <main :class="{ 'shell-scroll': !edgeToEdge }" class="shell-stage"><slot /></main>
    </div>
    <GcWindowResizeHandles @failure="emit('windowFailure', $event)" @success="emit('windowSuccess', $event)" />
    <div class="shell-status"><slot name="statusbar" /></div>
  </div>
</template>

<style scoped>
.app-shell { position: fixed; inset: 0; display: flex; flex-direction: column; height: 100%; min-height: 0; overflow: hidden; }
.shell-titlebar { height: var(--gc-shell-topbar-height); flex: none; border-bottom: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-topbar); }
.shell-titlebar.shell-macos { padding-left: var(--gc-shell-native-controls-inset); }
.shell-layout { display: flex; flex: 1; min-height: 0; }
.shell-rail { flex: none; }
.shell-stage { flex: 1; min-width: 0; min-height: 0; overflow: hidden; padding: var(--gc-island-gap); }
.shell-scroll { overflow: auto; }
.shell-status { height: var(--gc-shell-statusbar-height); flex: none; }
</style>
