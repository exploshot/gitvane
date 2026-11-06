<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useId, watch } from 'vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import { useNestedLayers } from '@/composables/useNestedLayers'
import { CONTEXT_MENU_GEOMETRY } from '@/constants/contextMenu'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  open?: boolean
  anchor?: HTMLElement | null
  label?: string
  focusOnOpen?: boolean
  restoreFocus?: boolean
  placement?: 'belowEnd' | 'belowStart'
  inline?: boolean
  surfaceVariant?: 'island' | 'menu'
  layer?: number
}>(), { open: true, anchor: null, label: undefined, focusOnOpen: false, restoreFocus: true, inline: false, surfaceVariant: 'island', layer: CONTEXT_MENU_GEOMETRY.layer })
const emit = defineEmits<{ close: [restoreFocus: boolean]; element: [element: HTMLElement | null] }>()
const panel = ref<InstanceType<typeof GcSurface> | null>(null)
const panelElement = computed(() => panel.value?.getElement() ?? null)
const layers = useNestedLayers(() => panelElement.value)
const headingId = `gc-popover-heading-${useId()}`
const position = ref<Record<string, string>>({})

function place(): void {
  if (props.placement === undefined || props.anchor === null || panelElement.value === null) return
  const rect = props.anchor.getBoundingClientRect()
  const margin = CONTEXT_MENU_GEOMETRY.viewportMargin
  const width = panelElement.value.offsetWidth
  const left = props.placement === 'belowEnd' ? rect.right - width : rect.left
  position.value = {
    position: 'fixed',
    left: `${Math.max(margin, Math.min(left, window.innerWidth - width - margin))}px`,
    top: `${Math.max(margin, Math.min(rect.bottom + CONTEXT_MENU_GEOMETRY.triggerGap, window.innerHeight - panelElement.value.offsetHeight - margin))}px`,
    zIndex: String(props.layer),
  }
}

function dismiss(restore: boolean): void {
  emit('close', restore)
  if (restore && props.restoreFocus) void nextTick(() => {
    if (props.anchor?.isConnected) props.anchor.focus()
  })
}
function onPointerDown(event: PointerEvent): void {
  if (!(event.target instanceof Node) || layers.contains(event.target) || props.anchor?.contains(event.target)) return
  dismiss(false)
}
function onFocusIn(event: FocusEvent): void {
  if (!(event.target instanceof Node) || layers.contains(event.target) || props.anchor?.contains(event.target)) return
  if (event.target instanceof Element && event.target.closest('[role="dialog"], [role="alertdialog"]')) return
  dismiss(false)
}
function onKeydown(event: KeyboardEvent): void {
  if (event.key !== 'Escape' || event.defaultPrevented) return
  event.preventDefault()
  event.stopPropagation()
  dismiss(true)
}
watch(panelElement, element => {
  emit('element', element)
  if (element !== null) {
    if (props.focusOnOpen) element.focus()
    void nextTick(place)
  }
}, { flush: 'post' })
watch(() => props.open, open => {
  if (open) {
    document.addEventListener('pointerdown', onPointerDown)
    document.addEventListener('focusin', onFocusIn)
    document.addEventListener('keydown', onKeydown)
    if (props.placement !== undefined) window.addEventListener('resize', place)
  } else {
    document.removeEventListener('pointerdown', onPointerDown)
    document.removeEventListener('focusin', onFocusIn)
    document.removeEventListener('keydown', onKeydown)
    window.removeEventListener('resize', place)
  }
}, { immediate: true })
onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', onPointerDown)
  document.removeEventListener('focusin', onFocusIn)
  document.removeEventListener('keydown', onKeydown)
  window.removeEventListener('resize', place)
  emit('element', null)
})
defineExpose({ focus: () => panelElement.value?.focus() })
</script>

<template>
  <GcSurface :variant="surfaceVariant" v-if="inline && open" ref="panel" as="section" role="dialog" tabindex="-1" :aria-labelledby="label ? headingId : undefined" v-bind="$attrs" :style="position">
    <span v-if="label" :id="headingId" class="sr-only">{{ label }}</span>
    <slot />
  </GcSurface>
  <Teleport v-else-if="!inline" to="body">
    <GcSurface :variant="surfaceVariant" v-if="open" ref="panel" as="section" role="dialog" tabindex="-1" :aria-labelledby="label ? headingId : undefined" v-bind="$attrs" :style="position">
      <span v-if="label" :id="headingId" class="sr-only">{{ label }}</span>
      <slot />
    </GcSurface>
  </Teleport>
</template>
