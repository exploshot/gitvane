<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, useId } from 'vue'

import { focusableWithin, trapTab } from '@/composables/useFocusTrap'
import { CONTEXT_MENU_GEOMETRY, CONTEXT_MENU_KEYS } from '@/constants/contextMenu'

const props = withDefaults(defineProps<{
  label: string
  disabled?: boolean
  triggerClass?: string
  panelClass?: string
  align?: 'start' | 'end'
}>(), { disabled: false, triggerClass: '', panelClass: '', align: 'end' })

defineSlots<{ default(): unknown; panel(): unknown }>()

const open = ref(false)
const trigger = ref<HTMLElement | null>(null)
const panel = ref<HTMLElement | null>(null)
const panelId = `gc-menu-button-${useId()}`
const panelTop = ref(0)
const panelLeft = ref(0)
let anchorRect: DOMRect | null = null

function menuItems(): HTMLElement[] {
  return focusableWithin(panel.value)
}

function place(): void {
  const anchor = trigger.value
  const element = panel.value
  if (anchor === null || element === null) return
  const rect = anchor.getBoundingClientRect()
  const margin = CONTEXT_MENU_GEOMETRY.viewportMargin
  const desiredLeft = props.align === 'end' ? rect.right - element.offsetWidth : rect.left
  panelLeft.value = Math.max(margin, Math.min(desiredLeft, window.innerWidth - element.offsetWidth - margin))
  panelTop.value = Math.max(margin, Math.min(rect.bottom + CONTEXT_MENU_GEOMETRY.triggerGap, window.innerHeight - element.offsetHeight - margin))
}

function removeListeners(): void {
  document.removeEventListener('pointerdown', onOutside)
  document.removeEventListener('keydown', onKeydown)
  window.removeEventListener('resize', dismiss)
  document.removeEventListener('scroll', onScroll, true)
}

function dismiss(): void { close() }

function triggerMoved(): boolean {
  const anchor = trigger.value
  if (anchor === null || !anchor.isConnected || anchorRect === null) return true
  const current = anchor.getBoundingClientRect()
  return current.top !== anchorRect.top || current.left !== anchorRect.left
    || current.right !== anchorRect.right || current.bottom !== anchorRect.bottom
}

function onScroll(event: Event): void {
  if (event.target instanceof Node && panel.value?.contains(event.target) === true) return
  if (triggerMoved()) close()
}

function close(restore = false): void {
  const wasOpen = open.value
  open.value = false
  removeListeners()
  if (!restore || !wasOpen) return
  const invoker = trigger.value
  if (invoker !== null && invoker.isConnected) invoker.focus()
}

function onOutside(event: Event): void {
  if (event.target instanceof Node
    && (panel.value?.contains(event.target) === true || trigger.value?.contains(event.target) === true)) return
  close()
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
  if (event.key === CONTEXT_MENU_KEYS.dismiss) {
    event.preventDefault()
    close(true)
    return
  }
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
  anchorRect = trigger.value?.getBoundingClientRect() ?? null
  document.addEventListener('pointerdown', onOutside)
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
    <button
      ref="trigger" type="button" data-ui="menu-button.trigger" :disabled="disabled"
      aria-haspopup="menu" :aria-expanded="open" :aria-controls="open ? panelId : undefined" :aria-label="label"
      class="inline-flex items-center justify-center focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
      :class="triggerClass" @click="toggle" @keydown="onTriggerKeydown"
    >
      <slot />
    </button>
    <Teleport to="body">
      <div
        v-if="open" :id="panelId" ref="panel" role="menu" tabindex="-1" :aria-label="label"
        data-ui="menu-button.panel"
        class="fixed overflow-auto rounded-gc-6 border border-bd bg-panel p-gc-4 text-tx shadow-lg"
        :class="panelClass"
        :style="{
          top: `${panelTop}px`,
          left: `${panelLeft}px`,
          maxWidth: `calc(100vw - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          maxHeight: `calc(100vh - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          zIndex: CONTEXT_MENU_GEOMETRY.layer,
        }"
        @click.capture="onPanelClick"
      >
        <slot name="panel" />
      </div>
    </Teleport>
  </div>
</template>
