<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import { TOAST_COPY, TOAST_SUCCESS_MS, useToastStore, type Toast } from '@/stores/toasts'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { MIN_HIT_TARGET_CLASSES } from '@/constants/shell'
const props = defineProps<{ toast: Toast }>()
const store = useToastStore()
const hovered = ref(false)
const focused = ref(false)
let timer: ReturnType<typeof setTimeout> | null = null
function clear(): void { if (timer !== null) clearTimeout(timer); timer = null }
watch([() => props.toast.id, () => props.toast.kind, hovered, focused], () => {
  clear()
  if (props.toast.kind === 'success' && !hovered.value && !focused.value) timer = setTimeout(() => store.dismiss(props.toast.id), TOAST_SUCCESS_MS)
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
      <details v-if="toast.details" class="mt-gc-8 text-tx2">
        <summary class="cursor-pointer">{{ TOAST_COPY.details }}</summary>
        <pre data-toast-details class="mt-gc-8 max-h-[40vh] overflow-auto whitespace-pre-wrap font-mono text-gc-11 [overflow-wrap:anywhere]">{{ toast.details }}</pre>
      </details>
    </div>
    <button v-if="toast.action" type="button" class="shrink-0 whitespace-nowrap text-ac underline disabled:cursor-wait disabled:opacity-dimmed" data-toast-action :disabled="toast.busy || toast.action.disabled?.()" @click="store.act(toast.id)">{{ toast.action.label }}</button>
    <button type="button" :class="[MIN_HIT_TARGET_CLASSES, 'text-tx3']" data-toast-dismiss :aria-label="TOAST_COPY.dismiss" @click="store.dismiss(toast.id)"><GcIcon name="x" aria-hidden="true" /></button>
  </div>
</template>
