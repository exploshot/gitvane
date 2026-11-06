<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcToast from '@/components/organisms/GcToast.vue'
import { computed, onBeforeUnmount, watch } from 'vue'
import { LAYER } from '@/constants/layers'
import { TOAST_VISIBLE_LIMIT } from '@/constants/toasts'
import { MESSAGE_COPY } from '@/constants/messages'
import { useToastStore } from '@/stores/toasts'
const store = useToastStore()
const visible = computed(() => store.items.slice(-TOAST_VISIBLE_LIMIT))
const overflow = computed(() => Math.max(0, store.items.length - visible.value.length))
const hiddenTimers = new Map<number, { timer: ReturnType<typeof setTimeout>; expiresAt: number }>()
watch(() => store.items.map(item => [item.id, item.expiresAt] as const), () => {
  const hidden = store.items.slice(0, overflow.value)
  const hiddenIds = new Set(hidden.map(item => item.id))
  for (const [id, scheduled] of hiddenTimers) if (!hiddenIds.has(id)) { clearTimeout(scheduled.timer); hiddenTimers.delete(id) }
  for (const toast of hidden) {
    const scheduled = hiddenTimers.get(toast.id)
    if (scheduled?.expiresAt === toast.expiresAt) continue
    if (scheduled !== undefined) clearTimeout(scheduled.timer)
    const timer = setTimeout(() => { hiddenTimers.delete(toast.id); store.dismiss(toast.id) }, Math.max(0, toast.expiresAt - Date.now()))
    hiddenTimers.set(toast.id, { timer, expiresAt: toast.expiresAt })
  }
}, { immediate: true })
onBeforeUnmount(() => { for (const scheduled of hiddenTimers.values()) clearTimeout(scheduled.timer); hiddenTimers.clear() })
function openMessages(): void { document.querySelector<HTMLButtonElement>('[data-ui="messages.trigger"]')?.click() }
</script>
<template>
  <div class="pointer-events-none fixed bottom-[calc(var(--gc-shell-statusbar-height)+var(--gc-size-16))] right-gc-16 flex max-h-[30vh] w-96 max-w-[calc(100vw-2rem)] flex-col gap-gc-8 overflow-y-auto" data-ui="toast-host" :style="{ zIndex: LAYER.toast }" aria-live="assertive" aria-relevant="additions text">
    <GcToast v-for="toast in visible" :key="toast.id" :toast="toast" />
    <GcButton size="sm" variant="surface" v-if="overflow > 0" type="button" class="pointer-events-auto self-stretch text-right text-ac2 shadow-lg" @click="openMessages">{{ MESSAGE_COPY.more(overflow) }}</GcButton>
  </div>
</template>
