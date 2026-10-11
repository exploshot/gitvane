<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcToast from '@/components/organisms/GcToast.vue'
import { computed, onBeforeUnmount, watch } from 'vue'
import { TOAST_ERROR_MS, TOAST_NOTICE_MS, TOAST_SUCCESS_MS, TOAST_VISIBLE_LIMIT } from '@/constants/toasts'
import { MESSAGE_COPY } from '@/constants/messages'
import { useToastStore } from '@/stores/toasts'
const store = useToastStore()
const visible = computed(() => store.items.slice(-TOAST_VISIBLE_LIMIT))
const overflow = computed(() => Math.max(0, store.items.length - visible.value.length))
const hiddenTimers = new Map<number, ReturnType<typeof setTimeout>>()
watch(() => store.items.map(item => [item.id, item.kind] as const), () => {
  const hidden = store.items.slice(0, overflow.value)
  const hiddenIds = new Set(hidden.map(item => item.id))
  for (const [id, timer] of hiddenTimers) if (!hiddenIds.has(id)) { clearTimeout(timer); hiddenTimers.delete(id) }
  for (const toast of hidden) {
    if (hiddenTimers.has(toast.id)) continue
    const duration = toast.kind === 'error' ? TOAST_ERROR_MS : toast.kind === 'warning' ? TOAST_NOTICE_MS : TOAST_SUCCESS_MS
    hiddenTimers.set(toast.id, setTimeout(() => { hiddenTimers.delete(toast.id); store.dismiss(toast.id) }, duration))
  }
}, { immediate: true })
onBeforeUnmount(() => { for (const timer of hiddenTimers.values()) clearTimeout(timer); hiddenTimers.clear() })
function openMessages(): void { document.querySelector<HTMLButtonElement>('[data-ui="messages.trigger"]')?.click() }
</script>
<template>
  <div class="pointer-events-none fixed bottom-[calc(var(--gc-shell-statusbar-height)+var(--gc-size-16))] right-gc-16 z-[1000] flex max-h-[30vh] w-96 max-w-[calc(100vw-2rem)] flex-col gap-gc-8 overflow-y-auto" data-ui="toast-host" aria-live="assertive" aria-relevant="additions text">
    <GcToast v-for="toast in visible" :key="toast.id" :toast="toast" />
    <GcButton unstyled v-if="overflow > 0" type="button" class="pointer-events-auto self-stretch rounded-gc-4 border border-bd bg-panel px-gc-8 py-gc-4 text-right text-gc-12 text-ac2 shadow-lg" @click="openMessages">{{ MESSAGE_COPY.more(overflow) }}</GcButton>
  </div>
</template>
