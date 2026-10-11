<script setup lang="ts">
import GcToast from '@/components/molecules/GcToast.vue'
import { computed } from 'vue'
import { TOAST_VISIBLE_LIMIT } from '@/constants/toasts'
import { MESSAGE_COPY } from '@/constants/messages'
import { useToastStore } from '@/stores/toasts'
const store = useToastStore()
const visible = computed(() => store.items.slice(-TOAST_VISIBLE_LIMIT))
const overflow = computed(() => Math.max(0, store.items.length - visible.value.length))
function openMessages(): void { document.querySelector<HTMLButtonElement>('[data-ui="messages.trigger"]')?.click() }
</script>
<template>
  <div class="pointer-events-none fixed bottom-[calc(var(--gc-shell-statusbar-height)+var(--gc-size-16))] right-gc-16 z-[1000] flex max-h-[30vh] w-96 max-w-[calc(100vw-2rem)] flex-col gap-gc-8 overflow-y-auto" data-ui="toast-host" aria-live="assertive" aria-relevant="additions text">
    <GcToast v-for="toast in visible" :key="toast.id" :toast="toast" />
    <button v-if="overflow > 0" type="button" class="pointer-events-auto self-stretch rounded-gc-4 border border-bd bg-panel px-gc-8 py-gc-4 text-right text-gc-12 text-ac2 shadow-lg" @click="openMessages">{{ MESSAGE_COPY.more(overflow) }}</button>
  </div>
</template>
