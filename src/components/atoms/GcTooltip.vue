<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useId, watch } from 'vue'

import { TOOLTIP_GEOMETRY } from '@/constants/tooltip'

const props = defineProps<{ text: string; triggerClass?: string }>()
defineSlots<{ default(props: { describedBy: string | undefined }): unknown }>()
const id = `gc-tooltip-${useId()}`
const trigger = ref<HTMLElement | null>(null)
const tooltip = ref<HTMLElement | null>(null)
const bubble = ref<HTMLElement | null>(null)
const hovered = ref(false)
const focused = ref(false)
const tooltipHovered = ref(false)
const dismissed = ref(false)
const positioned = ref(false)
const above = ref(false)
const left = ref(0)
const top = ref(0)
const maximumWidth = ref<number>(TOOLTIP_GEOMETRY.maximumWidth)
const maximumHeight = ref(0)
const visible = computed(() => props.text.trim().length > 0 && !dismissed.value && (hovered.value || focused.value || tooltipHovered.value))

function contains(element: HTMLElement | null, target: EventTarget | null): boolean {
  return target instanceof Node && element !== null && element.contains(target)
}
function enterTrigger(): void { hovered.value = true; dismissed.value = false }
function leaveTrigger(event: MouseEvent): void {
  hovered.value = false
  tooltipHovered.value = contains(tooltip.value, event.relatedTarget)
}
function focusTrigger(): void { focused.value = true; dismissed.value = false }
function blurTrigger(event: FocusEvent): void { focused.value = contains(trigger.value, event.relatedTarget) }
function leaveTooltip(event: MouseEvent): void {
  tooltipHovered.value = false
  hovered.value = contains(trigger.value, event.relatedTarget)
}
function dismiss(): void { tooltipHovered.value = false; dismissed.value = true }
function onKeydown(event: KeyboardEvent): void { if (event.key === 'Escape') dismiss() }
function onScroll(event: Event): void { if (!contains(tooltip.value, event.target)) dismiss() }
async function position(): Promise<void> {
  if (!visible.value) return
  const margin = TOOLTIP_GEOMETRY.viewportMargin
  maximumWidth.value = Math.max(0, Math.min(TOOLTIP_GEOMETRY.maximumWidth, window.innerWidth - margin * 2))
  maximumHeight.value = Math.max(0, window.innerHeight - margin * 2 - TOOLTIP_GEOMETRY.gap)
  await nextTick()
  if (!visible.value || trigger.value === null || bubble.value === null) return
  const anchor = trigger.value.getBoundingClientRect()
  const content = bubble.value.getBoundingClientRect()
  above.value = anchor.bottom + content.height + TOOLTIP_GEOMETRY.gap > window.innerHeight - margin
  left.value = Math.max(margin, Math.min(anchor.left + (anchor.width - content.width) / 2, window.innerWidth - content.width - margin))
  const desiredTop = above.value ? anchor.top - content.height - TOOLTIP_GEOMETRY.gap : anchor.bottom
  top.value = Math.max(margin, Math.min(desiredTop, window.innerHeight - content.height - TOOLTIP_GEOMETRY.gap - margin))
  positioned.value = true
}
function removeListeners(): void {
  document.removeEventListener('keydown', onKeydown)
  document.removeEventListener('scroll', onScroll, true)
  window.removeEventListener('resize', position)
}
watch(visible, (show) => {
  if (show) {
    document.addEventListener('keydown', onKeydown)
    document.addEventListener('scroll', onScroll, true)
    window.addEventListener('resize', position)
    void position()
  } else { positioned.value = false; tooltipHovered.value = false; removeListeners() }
})
watch(() => props.text, () => { if (visible.value) void position() })
onBeforeUnmount(removeListeners)
</script>

<template>
  <span ref="trigger" :class="['inline-flex min-w-0', props.triggerClass]" @mouseenter="enterTrigger" @mouseleave="leaveTrigger" @focusin="focusTrigger" @focusout="blurTrigger">
    <slot :describedBy="visible ? id : undefined" />
  </span>
  <Teleport to="body">
    <div v-if="visible" ref="tooltip" data-gc-tooltip
      :style="{ position: 'fixed', zIndex: TOOLTIP_GEOMETRY.layer, left: `${left}px`, top: `${top}px`, maxWidth: `${maximumWidth}px`, paddingTop: above ? 0 : `${TOOLTIP_GEOMETRY.gap}px`, paddingBottom: above ? `${TOOLTIP_GEOMETRY.gap}px` : 0, visibility: positioned ? 'visible' : 'hidden' }"
      @mouseenter="tooltipHovered = true" @mouseleave="leaveTooltip">
      <div :id="id" ref="bubble" role="tooltip" class="rounded-gc-6 border border-bd bg-elev px-gc-8 py-gc-6 text-gc-11 text-tx shadow-lg whitespace-pre-line"
        :style="{ maxHeight: `${maximumHeight}px`, overflow: 'auto', overflowWrap: 'anywhere' }">{{ text }}</div>
    </div>
  </Teleport>
</template>
