<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useId, watch } from 'vue'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  open?: boolean
  anchor?: HTMLElement | null
  label: string
  focusOnOpen?: boolean
  restoreFocus?: boolean
}>(), { open: true, anchor: null, focusOnOpen: false, restoreFocus: true })
const emit = defineEmits<{ close: []; element: [element: HTMLElement | null] }>()
const panel = ref<HTMLElement | null>(null)
const headingId = `gc-popover-heading-${useId()}`

function dismiss(restore: boolean): void {
  emit('close')
  if (restore && props.restoreFocus) void nextTick(() => {
    if (props.anchor?.isConnected) props.anchor.focus()
  })
}
function onPointerDown(event: PointerEvent): void {
  if (!(event.target instanceof Node) || panel.value?.contains(event.target) || props.anchor?.contains(event.target)) return
  dismiss(false)
}
function onKeydown(event: KeyboardEvent): void {
  if (event.key !== 'Escape') return
  event.preventDefault()
  event.stopPropagation()
  dismiss(true)
}
watch(panel, element => {
  emit('element', element)
  if (element !== null && props.focusOnOpen) void nextTick(() => element.focus())
}, { flush: 'post' })
watch(() => props.open, open => {
  if (open) document.addEventListener('pointerdown', onPointerDown)
  else document.removeEventListener('pointerdown', onPointerDown)
}, { immediate: true })
onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', onPointerDown)
  emit('element', null)
})
defineExpose({ focus: () => panel.value?.focus() })
</script>

<template>
  <Teleport to="body">
    <section v-if="open" ref="panel" role="dialog" tabindex="-1" :aria-labelledby="headingId" v-bind="$attrs" @keydown="onKeydown">
      <span :id="headingId" class="sr-only">{{ label }}</span>
      <slot />
    </section>
  </Teleport>
</template>
