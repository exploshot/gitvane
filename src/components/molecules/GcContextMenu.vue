<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useId } from 'vue'

import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import { useMenuInteraction } from '@/composables/useMenuInteraction'
import { CONTEXT_MENU_COPY, CONTEXT_MENU_GEOMETRY, CONTEXT_MENU_KEYS, withoutEmptySeparatorGroups } from '@/constants/contextMenu'
import type { ContextMenuAction, ContextMenuCommand } from '@/constants/contextMenu'

const props = withDefaults(defineProps<{ actions: readonly ContextMenuAction[]; as?: string; label?: string | null }>(), { as: 'div', label: null })
const menuLabel = computed(() => props.label === null ? CONTEXT_MENU_COPY.label : CONTEXT_MENU_COPY.labelFor(props.label))
const visibleActions = computed(() => withoutEmptySeparatorGroups(props.actions))
const emit = defineEmits<{ select: [id: string]; open: []; close: [] }>()

const open = ref(false)
const left = ref(0)
const top = ref(0)
const panel = ref<HTMLElement | null>(null)
const trigger = ref<HTMLElement | null>(null)
const requested = ref({ x: 0, y: 0 })
const reasonPrefix = `gc-menu-reason-${useId()}`
const interaction = useMenuInteraction({ panel, invoker: () => trigger.value, dismiss: () => close(true) })

function place(): void {
  const margin = CONTEXT_MENU_GEOMETRY.viewportMargin
  const element = panel.value
  const width = element === null ? CONTEXT_MENU_GEOMETRY.panelWidth : element.offsetWidth
  const height = element === null
    ? visibleActions.value.length * CONTEXT_MENU_GEOMETRY.estimatedItemHeight
    : element.offsetHeight
  left.value = Math.max(margin, Math.min(requested.value.x, window.innerWidth - width - margin))
  top.value = Math.max(margin, Math.min(requested.value.y, window.innerHeight - height - margin))
}

function removeListeners(): void {
  document.removeEventListener('pointerdown', onOutside)
}

function close(restore = false): void {
  const wasOpen = open.value
  open.value = false
  removeListeners()
  interaction.stop(restore && wasOpen, () => {
    if (wasOpen) emit('close')
  })
}

function onOutside(event: Event): void {
  if (event.target instanceof Node && panel.value?.contains(event.target) === true) return
  close(true)
}

function onKeydown(event: KeyboardEvent): void {
  if (!open.value) return
  if (event.key === CONTEXT_MENU_KEYS.dismiss) {
    event.preventDefault()
    close(true)
    return
  }
  interaction.onKeydown(event)
}

function onMouseDown(event: MouseEvent): void {
  if (visibleActions.value.length === 0) return
  if (event.button !== 2) return
  event.preventDefault()
  window.getSelection()?.removeAllRanges()
}

function onContextMenu(event: MouseEvent): void {
  if (visibleActions.value.length === 0) return
  event.preventDefault()
  const invoker = event.target instanceof HTMLElement ? event.target.closest('button,a[href]') : null
  trigger.value = invoker instanceof HTMLElement
    ? invoker
    : event.currentTarget instanceof HTMLElement ? event.currentTarget : null
  requested.value = { x: event.clientX, y: event.clientY }
  place()
  open.value = true
  document.addEventListener('pointerdown', onOutside)
  interaction.start(onKeydown)
  void nextTick(() => {
    if (!open.value) return
    place()
    interaction.focusFirst()
    emit('open')
  })
}

function choose(action: ContextMenuCommand): void {
  emit('select', action.id)
  close(true)
}

onBeforeUnmount(() => close())
</script>

<template>
  <component :is="as" tabindex="-1" @mousedown.capture="onMouseDown" @contextmenu.capture="onContextMenu">
    <slot />
    <Teleport to="body">
      <div
        v-if="open" ref="panel" role="menu" tabindex="-1" :aria-label="menuLabel"
        data-ui="context-menu"
        class="fixed overflow-y-auto rounded-gc-6 border border-bd bg-panel p-gc-4 text-tx shadow-lg"
        :style="{
          left: `${left}px`,
          top: `${top}px`,
          zIndex: CONTEXT_MENU_GEOMETRY.layer,
          width: `${CONTEXT_MENU_GEOMETRY.panelWidth}px`,
          maxWidth: `calc(100vw - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
          maxHeight: `calc(100vh - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
        }"
      >
        <template v-for="action in visibleActions" :key="action.id">
          <div v-if="action.kind === 'separator'" role="separator" class="my-gc-4 border-t border-bd" />
            <GcMenuItem v-else-if="action.kind === 'disabled'"
              unavailable :aria-describedby="`${reasonPrefix}-${action.id}`"
              class="block w-full cursor-not-allowed rounded-gc-4 px-gc-8 py-gc-6 text-left text-gc-12 opacity-dimmed"
              :class="action.destructive ? 'text-red' : 'text-tx'"
            >{{ action.label }}</GcMenuItem>
          <GcMenuItem
            v-else
            class="block w-full rounded-gc-4 px-gc-8 py-gc-6 text-left text-gc-12 hover:bg-elev"
            :class="action.destructive ? 'text-red' : 'text-tx'"
            @click="choose(action)"
          >{{ action.label }}</GcMenuItem>
          <span v-if="action.kind === 'disabled'" :id="`${reasonPrefix}-${action.id}`" class="sr-only">{{ action.reason }}</span>
        </template>
      </div>
    </Teleport>
  </component>
</template>
