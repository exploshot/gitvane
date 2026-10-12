<script setup lang="ts">
import { ref, toRef, useId } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { useFocusTrap } from '@/composables/useFocusTrap'
import { MODAL_COPY, MODAL_LAYER } from '@/constants/modal'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{ open: boolean, title: string, role?: 'dialog' | 'alertdialog', closeLabel?: string, panelClass?: string, bodyClass?: string, inline?: boolean }>(), { role: 'dialog', inline: false })
const emit = defineEmits<{ close: [] }>()
const dialog = ref<HTMLElement | null>(null)
const titleId = `gc-modal-title-${useId()}`

function close(): void {
  emit('close')
}

const { onKeydown } = useFocusTrap({
  container: dialog,
  active: toRef(props, 'open'),
  onDismiss: close,
})

function onScrim(event: MouseEvent): void {
  if (event.target !== event.currentTarget) return
  close()
}
</script>

<template>
  <section
    v-if="inline && open"
    ref="dialog"
    :role="role"
    aria-modal="true"
    :aria-labelledby="titleId"
    :aria-label="title"
    tabindex="-1"
    class="gc-modal gc-modal--inline"
    :class="panelClass"
    v-bind="$attrs"
    :style="{ zIndex: MODAL_LAYER }"
    @keydown="onKeydown"
  >
    <div class="gc-modal-inline-scrim" aria-hidden="true" @mousedown="close" />
    <header class="gc-modal-header">
      <h2 :id="titleId">{{ title }}</h2>
      <button type="button" data-modal-close :aria-label="closeLabel ?? MODAL_COPY.close" @click="close">
        <GcIcon name="close" size="tiny" />
      </button>
    </header>
    <div class="gc-modal-body" :class="bodyClass">
      <slot />
    </div>
    <footer v-if="$slots.actions" class="gc-modal-actions">
      <slot name="actions" />
    </footer>
  </section>
  <Teleport v-else-if="!inline" to="body">
    <div v-if="open" class="gc-modal-scrim" v-bind="$attrs" :style="{ zIndex: MODAL_LAYER }" @mousedown="onScrim">
      <section
        ref="dialog"
        :role="role"
        aria-modal="true"
        :aria-labelledby="titleId"
        :aria-label="title"
        tabindex="-1"
        class="gc-modal"
        :class="panelClass"
        @keydown="onKeydown"
      >
        <header class="gc-modal-header">
          <h2 :id="titleId">{{ title }}</h2>
          <button type="button" data-modal-close :aria-label="closeLabel ?? MODAL_COPY.close" @click="close">
            <GcIcon name="close" size="tiny" />
          </button>
        </header>
        <div class="gc-modal-body" :class="bodyClass">
          <slot />
        </div>
        <footer v-if="$slots.actions" class="gc-modal-actions">
          <slot name="actions" />
        </footer>
      </section>
    </div>
  </Teleport>
</template>

<style scoped>
.gc-modal-scrim { position: fixed; inset: 0; display: flex; align-items: center; justify-content: center; background: var(--gc-scrim); padding: var(--gc-size-16); }
.gc-modal { display: flex; flex-direction: column; min-width: 0; max-width: 100%; max-height: 100%; border: 1px solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); color: var(--gc-tx); box-shadow: 0 var(--gc-size-8) var(--gc-size-24) var(--gc-shadow); font-size: var(--gc-size-13); overflow: hidden; }
.gc-modal--inline { position: fixed; inset: var(--gc-size-16); max-width: calc(100vw - 2 * var(--gc-size-16)); max-height: calc(100vh - 2 * var(--gc-size-16)); margin: auto; overflow: visible; isolation: isolate; outline: var(--gc-modal-backdrop-spread) solid var(--gc-scrim); }
:where(.gc-modal--inline) { width: max-content; height: max-content; }
.gc-modal-inline-scrim { position: fixed; inset: 0; z-index: -1; }
.gc-modal-header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-12); border-bottom: 1px solid var(--gc-bd); }
.gc-modal-header h2 { font-size: var(--gc-size-13); font-weight: 600; }
.gc-modal-body { min-height: 0; overflow: auto; padding: var(--gc-size-12); }
.gc-modal-actions { display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-12); border-top: 1px solid var(--gc-bd); }
.gc-modal button:focus-visible, .gc-modal:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: -2px; }
</style>
