<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { REVIEW_SHORTCUT_SHEET_COPY as copy } from '@/constants/reviewAnalysis'
import {
  REVIEW_SHORTCUTS,
  REVIEW_SHORTCUT_GROUP_COPY,
  REVIEW_SHORTCUT_GROUP_ORDER,
  reviewShortcutKeyLabel,
} from '@/constants/reviewShortcuts'
import type { ReviewShortcut, ReviewShortcutGroup } from '@/constants/reviewShortcuts'
import { REVIEW_DETAIL_PANE_ICONS } from '@/constants/reviewDetailPane'

interface ShortcutSection {
  group: ReviewShortcutGroup
  label: string
  shortcuts: readonly ReviewShortcut[]
}

const props = defineProps<{ open: boolean }>()
const emit = defineEmits<{ close: [] }>()

const dialogRef = ref<HTMLElement | null>(null)
const closeRef = ref<HTMLButtonElement | null>(null)

const sections = computed<readonly ShortcutSection[]>(() => REVIEW_SHORTCUT_GROUP_ORDER
  .map((group) => ({
    group,
    label: REVIEW_SHORTCUT_GROUP_COPY[group],
    shortcuts: REVIEW_SHORTCUTS.filter((shortcut) => shortcut.group === group && shortcut.keys.length > 0),
  }))
  .filter((section) => section.shortcuts.length > 0))

function focusables(): readonly HTMLElement[] {
  const root = dialogRef.value
  if (root === null) return []
  return [...root.querySelectorAll<HTMLElement>('button, [href], [tabindex]:not([tabindex="-1"])')]
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    emit('close')
    return
  }
  if (event.key !== 'Tab') return
  const candidates = focusables()
  const first = candidates[0]
  const last = candidates[candidates.length - 1]
  if (first === undefined || last === undefined) return
  event.preventDefault()
  const forward = !event.shiftKey
  const current = document.activeElement
  const index = candidates.findIndex((candidate) => candidate === current)
  const nextIndex = index < 0
    ? (forward ? 0 : candidates.length - 1)
    : (index + (forward ? 1 : candidates.length - 1)) % candidates.length
  candidates[nextIndex]?.focus()
}

watch(() => props.open, (open) => {
  if (!open) return
  void nextTick(() => closeRef.value?.focus())
}, { immediate: true })
</script>

<template>
  <div v-if="open" class="review-shortcut-sheet-backdrop" @click.self="emit('close')">
    <section
      ref="dialogRef"
      role="dialog"
      aria-modal="true"
      :aria-label="copy.title"
      class="review-shortcut-sheet"
      @keydown="onKeydown"
    >
      <header class="review-shortcut-sheet-header">
        <h2>{{ copy.title }}</h2>
        <button ref="closeRef" type="button" class="review-shortcut-sheet-close" :aria-label="copy.closeLabel" @click="emit('close')">
          <GcIcon :name="REVIEW_DETAIL_PANE_ICONS.close" size="control" />
        </button>
      </header>
      <div class="review-shortcut-sheet-body">
        <section v-for="section in sections" :key="section.group" class="review-shortcut-group">
          <h3>{{ section.label }}</h3>
          <dl>
            <div v-for="shortcut in section.shortcuts" :key="shortcut.id" class="review-shortcut-row" :data-review-shortcut="shortcut.id">
              <dt>
                <kbd v-for="key in shortcut.keys" :key="key">{{ reviewShortcutKeyLabel(key) }}</kbd>
              </dt>
              <dd>{{ shortcut.description }}</dd>
            </div>
          </dl>
        </section>
      </div>
    </section>
  </div>
</template>

<style scoped>
.review-shortcut-sheet-backdrop {
  position: absolute;
  inset: 0;
  z-index: 20;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--gc-review-overlay-bg);
}
.review-shortcut-sheet {
  display: flex;
  max-width: var(--gc-review-shortcut-sheet-width);
  max-height: 100%;
  flex-direction: column;
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius);
  background: var(--gc-elev);
  box-shadow: var(--gc-review-node-shadow-lift);
}
.review-shortcut-sheet-header {
  display: flex;
  flex: none;
  align-items: center;
  justify-content: space-between;
  gap: var(--gc-size-12);
  border-bottom: var(--gc-size-1) solid var(--gc-bd);
  padding: var(--gc-size-12);
}
.review-shortcut-sheet-header h2 { color: var(--gc-tx); font-size: var(--gc-size-14); font-weight: 650; }
.review-shortcut-sheet-close { display: inline-flex; align-items: center; justify-content: center; color: var(--gc-tx2); }
.review-shortcut-sheet-close:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-shortcut-sheet-body { display: grid; min-height: 0; gap: var(--gc-size-14); overflow: auto; padding: var(--gc-size-12); }
.review-shortcut-group h3 {
  margin-bottom: var(--gc-size-6);
  color: var(--gc-tx3);
  font-size: var(--gc-size-10_5);
  font-weight: 600;
  letter-spacing: var(--gc-track-badge);
  text-transform: uppercase;
}
.review-shortcut-group dl { display: grid; gap: var(--gc-size-4); }
.review-shortcut-row { display: grid; align-items: baseline; gap: var(--gc-size-8); grid-template-columns: auto minmax(0, 1fr); }
.review-shortcut-row dt { display: flex; gap: var(--gc-size-3); }
.review-shortcut-row dd { color: var(--gc-tx2); font-size: var(--gc-size-12); }
kbd {
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-4);
  background: var(--gc-panel);
  padding: var(--gc-size-1) var(--gc-size-6);
  color: var(--gc-tx);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11);
}
</style>
