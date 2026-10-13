<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { onBeforeUnmount, ref, watch } from 'vue'
import { TOAST_COPY, useToastStore, type Toast } from '@/stores/toasts'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTechnicalDetails from '@/components/molecules/GcTechnicalDetails.vue'
const props = defineProps<{ toast: Toast }>()
const store = useToastStore()
const hovered = ref(false)
const focused = ref(false)
let timer: ReturnType<typeof setTimeout> | null = null
let remainingMs = Math.max(0, props.toast.expiresAt - Date.now())
let startedAt = 0
let activeId = props.toast.id
let activeExpiresAt = props.toast.expiresAt
function clear(): void { if (timer !== null) clearTimeout(timer); timer = null }
watch([() => props.toast.id, () => props.toast.expiresAt, hovered, focused], ([id, expiresAt]) => {
  if (timer !== null) remainingMs = Math.max(0, remainingMs - (Date.now() - startedAt))
  clear()
  if (id !== activeId || expiresAt !== activeExpiresAt) {
    remainingMs = Math.max(0, expiresAt - Date.now())
    activeId = id
    activeExpiresAt = expiresAt
  }
  if (!hovered.value && !focused.value) {
    startedAt = Date.now()
    timer = setTimeout(() => store.dismiss(id), remainingMs)
  }
}, { immediate: true })
function blur(event: FocusEvent): void {
  if (event.currentTarget instanceof HTMLElement && event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) return
  focused.value = false
}
onBeforeUnmount(clear)
</script>
<template>
  <div class="pointer-events-auto flex items-start gap-gc-8 rounded-gc-6 border bg-panel p-gc-12 shadow-lg" :class="toast.kind === 'error' ? 'border-red' : toast.kind === 'warning' ? 'border-amber' : 'border-green'"
    :role="toast.kind === 'error' ? 'alert' : 'status'" aria-atomic="true" :data-toast-kind="toast.kind"
    @mouseenter="hovered = true" @mouseleave="hovered = false" @focusin="focused = true" @focusout="blur">
    <div class="min-w-0 flex-1 break-words text-gc-13 text-tx">
      <p>{{ toast.message }}</p>
      <GcTechnicalDetails v-if="toast.details" :text="toast.details" />
    </div>
    <GcButton size="text" variant="link" v-if="toast.action" type="button" class="shrink-0 whitespace-nowrap disabled:cursor-wait" data-toast-action :disabled="toast.busy || toast.action.disabled?.()" @click="store.act(toast.id)">{{ toast.action.label }}</GcButton>
    <GcButton size="iconSmall" variant="mutedIcon" type="button" data-toast-dismiss :aria-label="TOAST_COPY.dismiss" @click="store.dismiss(toast.id)"><GcIcon name="x" aria-hidden="true" /></GcButton>
  </div>
</template>
