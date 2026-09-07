<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref } from 'vue'

import GcTooltip from '@/components/atoms/GcTooltip.vue'

export interface ContextMenuAction {
  id: string
  label: string
  disabled?: boolean
  disabledReason?: string
  destructive?: boolean
  separator?: boolean
}

const props = defineProps<{ actions: readonly ContextMenuAction[] }>()
const emit = defineEmits<{ select: [id: string] }>()

const open = ref(false)
const left = ref(0)
const top = ref(0)
const panel = ref<HTMLElement | null>(null)
const trigger = ref<HTMLElement | null>(null)

function close(restore = false): void {
  open.value = false
  document.removeEventListener('pointerdown', onOutside)
  document.removeEventListener('keydown', onKeydown)
  if (restore) void nextTick(() => trigger.value?.focus())
}

function onOutside(event: Event): void {
  if (event.target instanceof Node && panel.value?.contains(event.target)) return
  close()
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key !== 'Escape') return
  event.preventDefault()
  close(true)
}

function onMouseDown(event: MouseEvent): void {
  if (event.button !== 2) return
  event.preventDefault()
  window.getSelection()?.removeAllRanges()
}

function onContextMenu(event: MouseEvent): void {
  event.preventDefault()
  trigger.value = event.currentTarget instanceof HTMLElement ? event.currentTarget : null
  left.value = Math.min(event.clientX, window.innerWidth - 220)
  top.value = Math.max(12, Math.min(event.clientY, window.innerHeight - props.actions.length * 36 - 16))
  open.value = true
  document.addEventListener('pointerdown', onOutside)
  document.addEventListener('keydown', onKeydown)
  void nextTick(() => panel.value?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus())
}

function choose(action: ContextMenuAction): void {
  if (action.disabled) return
  emit('select', action.id)
  close()
}

onBeforeUnmount(() => close())
</script>

<template>
  <div class="block" @mousedown.capture="onMouseDown" @contextmenu.capture="onContextMenu">
    <slot />
    <Teleport to="body">
      <div
        v-if="open" ref="panel" role="menu" tabindex="-1"
        class="fixed z-[900] max-h-[calc(100vh-24px)] w-[360px] max-w-[calc(100vw-24px)] overflow-y-auto rounded-gc-6 border border-bd bg-panel p-gc-4 text-tx shadow-lg"
        :style="{ left: `${left}px`, top: `${top}px` }"
      >
        <template v-for="action in actions" :key="action.id">
          <div v-if="action.separator" role="separator" class="my-gc-4 border-t border-bd" />
          <GcTooltip v-else trigger-class="block w-full" :text="action.disabled ? action.disabledReason ?? 'This action is not available yet.' : ''" v-slot="{ describedBy }">
            <button
              type="button" role="menuitem" :disabled="action.disabled" :aria-describedby="describedBy"
              class="block w-full rounded-gc-4 px-gc-8 py-gc-6 text-left text-gc-12 hover:bg-elev disabled:cursor-not-allowed disabled:opacity-dimmed"
              :class="action.destructive ? 'text-red' : 'text-tx'"
              @click="choose(action)"
            >{{ action.label }}</button>
          </GcTooltip>
        </template>
      </div>
    </Teleport>
  </div>
</template>