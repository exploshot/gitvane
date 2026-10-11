<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useId } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { focusableWithin, trapTab } from '@/composables/useFocusTrap'
import { CONTEXT_MENU_GEOMETRY, CONTEXT_MENU_KEYS } from '@/constants/contextMenu'

const props = withDefaults(defineProps<{
  label: string
  disabled?: boolean
  triggerClass?: string
  panelClass?: string
  appearance?: 'default' | 'command'
  align?: 'start' | 'end'
}>(), { disabled: false, triggerClass: '', panelClass: '', align: 'end', appearance: 'default' })

defineSlots<{ default(): unknown; panel(): unknown }>()

const open = ref(false)
const trigger = ref<InstanceType<typeof GcButton> | null>(null)
const panel = ref<HTMLElement | null>(null)
const panelId = `gc-menu-button-${useId()}`
const panelTop = ref(0)
const panelLeft = ref(0)
let anchorRect: DOMRect | null = null

function menuItems(): HTMLElement[] {
  return focusableWithin(panel.value)
}

function place(): void {
  const anchor = trigger.value?.getElement() ?? null
  const element = panel.value
  if (anchor === null || element === null) return
  const rect = anchor.getBoundingClientRect()
  const margin = CONTEXT_MENU_GEOMETRY.viewportMargin
  const desiredLeft = props.align === 'end' ? rect.right - element.offsetWidth : rect.left
  panelLeft.value = Math.max(margin, Math.min(desiredLeft, window.innerWidth - element.offsetWidth - margin))
  panelTop.value = Math.max(margin, Math.min(rect.bottom + CONTEXT_MENU_GEOMETRY.triggerGap, window.innerHeight - element.offsetHeight - margin))
}

function removeListeners(): void {
  document.removeEventListener('keydown', onKeydown)
  window.removeEventListener('resize', dismiss)
  document.removeEventListener('scroll', onScroll, true)
}

function dismiss(): void { close(true) }

function triggerMoved(): boolean {
  const anchor = trigger.value?.getElement() ?? null
  if (anchor === null || !anchor.isConnected || anchorRect === null) return true
  const current = anchor.getBoundingClientRect()
  return current.top !== anchorRect.top || current.left !== anchorRect.left
    || current.right !== anchorRect.right || current.bottom !== anchorRect.bottom
}

function onScroll(event: Event): void {
  if (event.target instanceof Node && panel.value?.contains(event.target) === true) return
  if (triggerMoved()) close(true)
}

function close(restore = false): void {
  const wasOpen = open.value
  open.value = false
  removeListeners()
  if (!restore || !wasOpen) return
  const invoker = trigger.value?.getElement() ?? null
  if (invoker !== null && invoker.isConnected) invoker.focus()
}

function focusAt(index: number): void {
  const elements = menuItems()
  if (elements.length === 0) {
    panel.value?.focus()
    return
  }
  const bounded = ((index % elements.length) + elements.length) % elements.length
  elements[bounded]?.focus()
}

function onKeydown(event: KeyboardEvent): void {
  if (!open.value) return
  const elements = menuItems()
  const active = document.activeElement
  const index = active instanceof HTMLElement ? elements.indexOf(active) : -1
  if (event.key === CONTEXT_MENU_KEYS.next) {
    event.preventDefault()
    focusAt(index + 1)
    return
  }
  if (event.key === CONTEXT_MENU_KEYS.previous) {
    event.preventDefault()
    focusAt(index <= 0 ? elements.length - 1 : index - 1)
    return
  }
  if (event.key === CONTEXT_MENU_KEYS.first) {
    event.preventDefault()
    focusAt(0)
    return
  }
  if (event.key === CONTEXT_MENU_KEYS.last) {
    event.preventDefault()
    focusAt(elements.length - 1)
    return
  }
  trapTab(panel.value, event)
}

async function show(): Promise<void> {
  if (props.disabled || open.value) return
  open.value = true
  anchorRect = trigger.value?.getElement()?.getBoundingClientRect() ?? null
  document.addEventListener('keydown', onKeydown)
  window.addEventListener('resize', dismiss)
  document.addEventListener('scroll', onScroll, true)
  await nextTick()
  if (!open.value) return
  place()
  focusAt(0)
}

function toggle(): void {
  if (open.value) {
    close(true)
    return
  }
  void show()
}

function onTriggerKeydown(event: KeyboardEvent): void {
  if (open.value) return
  if (event.key !== CONTEXT_MENU_KEYS.next && event.key !== CONTEXT_MENU_KEYS.previous) return
  event.preventDefault()
  void show()
}

function onPanelClick(event: MouseEvent): void {
  const target = event.target
  if (!(target instanceof HTMLElement)) return
  const activated = target.closest('button:not(:disabled),a[href]')
  if (activated === null || panel.value?.contains(activated) !== true) return
  close()
}

onBeforeUnmount(() => close())

defineExpose({ close })
</script>

<template>
  <div class="relative inline-flex">
    <GcButton
      unstyled ref="trigger" type="button" data-ui="menu-button.trigger" :disabled="disabled"
      aria-haspopup="menu" :aria-expanded="open" :aria-controls="open ? panelId : undefined" :aria-label="label"
      class="inline-flex items-center justify-center focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
      :class="[triggerClass, { 'gc-menu-button-trigger--command': appearance === 'command' }]" @click="toggle" @keydown="onTriggerKeydown"
    >
      <slot />
    </GcButton>
    <GcPopover
        :open="open" :anchor="trigger?.getElement()" :id="panelId" :label="label" role="menu" :aria-label="label"
        data-ui="menu-button.panel"
        class="fixed overflow-auto p-gc-4 text-tx"
        :class="[panelClass, { 'gc-menu-button-panel--command': appearance === 'command' }]"
        :style="{
          top: `${panelTop}px`,
          left: `${panelLeft}px`,
          maxWidth: `calc(100vw - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          maxHeight: `calc(100vh - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          zIndex: CONTEXT_MENU_GEOMETRY.layer,
        }"
        @element="panel = $event" @close="close(true)"
        @click.capture="onPanelClick"
      >
        <slot name="panel" />
    </GcPopover>
  </div>
</template>

<style scoped>
.gc-menu-button-trigger--command { padding: var(--gc-size-4); border-radius: var(--gc-size-4); color: var(--gc-tx2); }
.gc-menu-button-trigger--command:hover:not(:disabled) { background: var(--gc-elev); }
.gc-menu-button-panel--command { min-width: var(--gc-size-210); }
.gc-menu-button-panel--command :deep([role=menuitem]) { display: block; width: 100%; padding: var(--gc-size-6) var(--gc-size-8); border-radius: var(--gc-size-4); text-align: left; font-size: var(--gc-size-12); }
.gc-menu-button-panel--command :deep([role=menuitem]:hover:not(:disabled)) { background: var(--gc-elev); }
.gc-menu-button-panel--command :deep([role=menuitem]:disabled) { opacity: .5; cursor: default; }
.gc-menu-button-panel--command :deep(.menu-separator) { height: var(--gc-size-1); margin: var(--gc-size-4) 0; background: var(--gc-bd); }
.gc-menu-button-panel--command :deep(.menu-danger) { color: var(--gc-red); }
</style>
