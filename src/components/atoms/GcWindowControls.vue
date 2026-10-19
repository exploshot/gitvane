<script setup lang="ts">
import { watch } from 'vue'
import { useWindowChrome, type WindowControlOperation } from '@/composables/useWindowChrome'
import { WINDOW_CHROME_COPY as copy } from '@/constants/windowChrome'
import GcIcon from '@/components/atoms/GcIcon.vue'

const { enabled, maximized, outcome, minimize, close, toggleMaximize } = useWindowChrome()
const emit = defineEmits<{ failure: [detail: { operation: WindowControlOperation; message: string; retry: () => Promise<void> }]; success: [operation: WindowControlOperation] }>()
watch(outcome, result => {
  if (result === null) return
  if (result.success) emit('success', result.operation)
  else emit('failure', { operation: result.operation, message: result.message, retry: result.retry })
}, { flush: 'sync' })
</script>

<template>
  <div v-if="enabled" class="window-controls" role="group" :aria-label="copy.controls">
    <button type="button" :aria-label="copy.minimize" :title="copy.minimize" @click="minimize"><GcIcon name="minimize2" aria-hidden="true" /></button>
    <button type="button" :aria-label="maximized ? copy.restore : copy.maximize" :title="maximized ? copy.restore : copy.maximize" @click="toggleMaximize"><GcIcon :name="maximized ? 'maximize2' : 'minimize2'" aria-hidden="true" /></button>
    <button type="button" :aria-label="copy.close" :title="copy.close" @click="close"><GcIcon name="x" aria-hidden="true" /></button>
  </div>
</template>

<style scoped>
.window-controls { display: flex; align-items: center; align-self: stretch; flex-shrink: 0; }
button { width: var(--gc-size-36); color: var(--gc-tx); border-radius: var(--gc-size-4); }
button:hover, button:focus-visible { background: var(--gc-elev); outline: 1px solid var(--gc-ac); }
</style>
