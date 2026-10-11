<script setup lang="ts">
import { computed } from 'vue'

import GcModal from '@/components/atoms/GcModal.vue'
import { REVIEW_SHORTCUT_SHEET_COPY as copy } from '@/constants/reviewAnalysis'
import {
  REVIEW_SHORTCUTS,
  REVIEW_SHORTCUT_GROUP_COPY,
  REVIEW_SHORTCUT_GROUP_ORDER,
  reviewShortcutKeyLabel,
} from '@/constants/reviewShortcuts'
import type { ReviewShortcut, ReviewShortcutGroup } from '@/constants/reviewShortcuts'

interface ShortcutSection {
  group: ReviewShortcutGroup
  label: string
  shortcuts: readonly ReviewShortcut[]
}

defineProps<{ open: boolean }>()
const emit = defineEmits<{ close: [] }>()
const sections = computed<readonly ShortcutSection[]>(() => REVIEW_SHORTCUT_GROUP_ORDER
  .map((group) => ({ group, label: REVIEW_SHORTCUT_GROUP_COPY[group],
    shortcuts: REVIEW_SHORTCUTS.filter((shortcut) => shortcut.group === group && shortcut.keys.length > 0) }))
  .filter((section) => section.shortcuts.length > 0))
</script>

<template>
  <GcModal :open="open" :title="copy.title" :close-label="copy.closeLabel" @close="emit('close')">
    <div class="review-shortcut-sheet-body">
      <section v-for="section in sections" :key="section.group" class="review-shortcut-group">
        <h3>{{ section.label }}</h3>
        <dl>
          <div v-for="shortcut in section.shortcuts" :key="shortcut.id" class="review-shortcut-row" :data-review-shortcut="shortcut.id">
            <dt><kbd v-for="key in shortcut.keys" :key="key">{{ reviewShortcutKeyLabel(key) }}</kbd></dt>
            <dd>{{ shortcut.description }}</dd>
          </div>
        </dl>
      </section>
    </div>
  </GcModal>
</template>

<style scoped>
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
