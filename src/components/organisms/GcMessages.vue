<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { nextTick, onBeforeUnmount, ref, useId } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { trapTab } from '@/composables/useFocusTrap'
import { CONTEXT_MENU_GEOMETRY } from '@/constants/contextMenu'
import { MESSAGE_COPY as copy } from '@/constants/messages'
import { MIN_HIT_TARGET_CLASSES } from '@/constants/shell'
import { useMessagesStore, type Message } from '@/stores/messages'

const store = useMessagesStore()
const { items, unread } = storeToRefs(store)
const open = ref(false)
const trigger = ref<InstanceType<typeof GcButton> | null>(null)
const panel = ref<HTMLElement | null>(null)
const panelId = `gc-messages-${useId()}`
const headingId = `${panelId}-heading`
const panelBottom = ref(0)
const panelLeft = ref(0)

function place(): void {
  const anchor = trigger.value?.getElement() ?? null
  const element = panel.value
  if (anchor === null || element === null) return
  const rect = anchor.getBoundingClientRect()
  const margin = CONTEXT_MENU_GEOMETRY.viewportMargin
  panelBottom.value = Math.max(margin, window.innerHeight - rect.top + CONTEXT_MENU_GEOMETRY.triggerGap)
  panelLeft.value = Math.max(margin, Math.min(rect.left, window.innerWidth - element.offsetWidth - margin))
}

function onOutside(event: Event): void {
  if (event.target instanceof Node && (panel.value?.contains(event.target) || trigger.value?.getElement()?.contains(event.target))) return
  close()
}

function onResize(): void { close() }

function removeListeners(): void {
  document.removeEventListener('pointerdown', onOutside)
  window.removeEventListener('resize', onResize)
}

function close(restore = false): void {
  const wasOpen = open.value
  open.value = false
  removeListeners()
  if (restore && wasOpen) void nextTick(() => trigger.value?.focus())
}

async function show(): Promise<void> {
  open.value = true
  store.markRead()
  document.addEventListener('pointerdown', onOutside)
  window.addEventListener('resize', onResize)
  await nextTick()
  if (!open.value) return
  place()
  panel.value?.focus()
}

function toggle(): void { if (open.value) close(true); else void show() }

function onKeydown(event: KeyboardEvent): void {
  trapTab(panel.value, event)
}

async function clearAll(): Promise<void> {
  store.clear()
  await nextTick()
  panel.value?.focus()
}

async function copyDetail(item: Message): Promise<void> {
  try {
    await navigator.clipboard.writeText(item.detail ?? item.text)
  } catch {
    store.add({ key: 'messages:clipboard', severity: 'error', source: copy.heading, text: copy.copyFailed })
  }
}

onBeforeUnmount(removeListeners)
</script>

<template>
  <span class="inline-flex shrink-0 items-center" data-ui="messages">
    <GcButton size="content" variant="ghost" ref="trigger" type="button" data-ui="messages.trigger" aria-haspopup="dialog"
      :aria-expanded="open" :aria-controls="open ? panelId : undefined"
      :aria-label="`${copy.trigger}: ${copy.unread(unread.error, unread.warning, unread.info)}`"
      class="inline-flex items-center gap-gc-6 rounded-gc-3 px-gc-4 hover:text-tx focus-visible:outline focus-visible:outline-ac"
      @click="toggle" @keydown.esc="close(true)"
    >
      <GcIcon name="warning" size="tiny" aria-hidden="true" />
      <span>{{ copy.trigger }}</span>
      <span v-if="unread.error > 0" data-ui="messages.badge" class="rounded-gc-4 bg-red px-gc-4 font-mono text-bg" aria-hidden="true">{{ unread.error }}</span>
      <span v-if="unread.warning > 0" data-ui="messages.badge" class="rounded-gc-4 bg-amber px-gc-4 font-mono text-bg" aria-hidden="true">{{ unread.warning }}</span>
      <span v-if="unread.info > 0" data-ui="messages.badge" class="rounded-gc-4 bg-ac px-gc-4 font-mono text-bg" aria-hidden="true">{{ unread.info }}</span>
    </GcButton>
    <GcPopover :open="open" :anchor="trigger?.getElement()" :label="copy.heading" @element="panel = $event" @close="close(true)"
        :id="panelId" :aria-labelledby="headingId"
        data-ui="messages.panel" @keydown="onKeydown"
        class="fixed w-[32rem] overflow-auto rounded-gc-6 border border-bd bg-panel p-gc-8 text-gc-12 text-tx shadow-lg focus:outline-none"
        :style="{
          bottom: `${panelBottom}px`, left: `${panelLeft}px`,
          maxWidth: `calc(100vw - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          maxHeight: `calc(100vh - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          zIndex: CONTEXT_MENU_GEOMETRY.layer,
        }"
      >
        <div class="flex items-center justify-between px-gc-4 pb-gc-6">
          <h2 :id="headingId" class="text-gc-11 font-semibold uppercase text-tx3">{{ copy.heading }}</h2>
          <GcButton size="content" variant="ghost" v-if="items.length > 0" type="button" data-ui="messages.clear" class="gc-settings-button" @click="clearAll">{{ copy.clear }}</GcButton>
        </div>
        <p v-if="items.length === 0" class="px-gc-4 py-gc-6 text-tx3" data-ui="messages.empty">{{ copy.empty }}</p>
        <ul v-else class="flex flex-col gap-gc-2">
          <li v-for="item in [...items].reverse()" :key="item.id" data-ui="messages.item" class="flex flex-col gap-gc-4 rounded-gc-4 px-gc-4 py-gc-6">
            <div class="flex items-center gap-gc-6">
              <GcIcon name="warning" size="tiny" :class="item.severity === 'error' ? 'text-red' : item.severity === 'warning' ? 'text-amber' : 'text-ac'" aria-hidden="true" />
              <span class="min-w-0 flex-1 truncate font-semibold">{{ item.source }}</span>
              <span v-if="item.count > 1" class="font-mono text-tx3">{{ item.count }}×</span>
              <GcButton size="content" variant="ghost" type="button" data-ui="messages.dismiss" :class="[MIN_HIT_TARGET_CLASSES, 'text-tx3 hover:text-tx']" :aria-label="copy.dismiss" @click="store.dismiss(item.id)">
                <GcIcon name="close" size="tiny" aria-hidden="true" />
              </GcButton>
            </div>
            <p class="whitespace-normal break-words" data-ui="messages.text">{{ item.text }}</p>
            <p v-if="item.detail" class="whitespace-normal break-words font-mono text-gc-11 text-tx2">{{ item.detail }}</p>
            <div class="flex items-center justify-between gap-gc-6 text-gc-11 text-tx3">
              <time :datetime="new Date(item.timestamp).toISOString()">{{ copy.timestamp(item.timestamp) }}</time>
              <div class="flex items-center gap-gc-6">
                <GcButton size="content" variant="ghost" v-if="item.action" type="button" data-ui="messages.action" class="gc-settings-button" :disabled="item.busy || item.action.disabled?.()" @click="store.act(item.id)">{{ item.action.label }}</GcButton>
                <GcButton size="content" variant="ghost" type="button" data-ui="messages.copy" class="gc-settings-button" @click="copyDetail(item)">{{ copy.copy }}</GcButton>
              </div>
            </div>
          </li>
        </ul>
    </GcPopover>
  </span>
</template>
