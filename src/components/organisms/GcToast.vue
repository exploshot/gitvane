<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { onBeforeUnmount, ref, watch } from 'vue'
import { TOAST_COPY, TOAST_NOTICE_MS, TOAST_SUCCESS_MS, TOAST_ERROR_MS, useToastStore, type Toast } from '@/stores/toasts'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { MIN_HIT_TARGET_CLASSES } from '@/constants/shell'
import GcTechnicalDetails from '@/components/molecules/GcTechnicalDetails.vue'
const props = defineProps<{ toast: Toast }>()
const store = useToastStore()
const hovered = ref(false)
const focused = ref(false)
let timer: ReturnType<typeof setTimeout> | null = null
let remainingMs = duration(props.toast.kind)
let startedAt = 0
let activeId = props.toast.id
let activeKind = props.toast.kind
function duration(kind: Toast['kind']): number {
  return kind === 'error' ? TOAST_ERROR_MS : kind === 'warning' ? TOAST_NOTICE_MS : TOAST_SUCCESS_MS
}
function clear(): void { if (timer !== null) clearTimeout(timer); timer = null }
watch([() => props.toast.id, () => props.toast.kind, hovered, focused], ([id, kind]) => {
  if (timer !== null) remainingMs = Math.max(0, remainingMs - (Date.now() - startedAt))
  clear()
  if (id !== activeId || kind !== activeKind) {
    remainingMs = duration(kind)
    activeId = id
    activeKind = kind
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
    <GcButton unstyled v-if="toast.action" type="button" class="shrink-0 whitespace-nowrap text-ac underline disabled:cursor-wait disabled:opacity-dimmed" data-toast-action :disabled="toast.busy || toast.action.disabled?.()" @click="store.act(toast.id)">{{ toast.action.label }}</GcButton>
    <GcButton unstyled type="button" :class="[MIN_HIT_TARGET_CLASSES, 'text-tx3']" data-toast-dismiss :aria-label="TOAST_COPY.dismiss" @click="store.dismiss(toast.id)"><GcIcon name="x" aria-hidden="true" /></GcButton>
  </div>
</template>
