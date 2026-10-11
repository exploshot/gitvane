<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import { computed, ref } from 'vue'

import GcKeyCap from '@/components/atoms/GcKeyCap.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import {
  KEYBOARD_SHORTCUT_GROUP_ORDER,
  KEYBOARD_SHORTCUTS,
  KEYBOARD_SHORTCUTS_COPY as copy,
  keyboardShortcutChord,
  resolvedKeyboardShortcut,
} from '@/constants/keyboardShortcuts'
import type { KeyboardShortcut, KeyboardShortcutGroup } from '@/constants/keyboardShortcuts'
import { useSettingsStore } from '@/stores/settings'

defineProps<{ open: boolean }>()
const emit = defineEmits<{ close: [] }>()

const query = ref('')
const isMac = reservesMacOsChromeInset()
const settings = useSettingsStore()

const filtered = computed<readonly KeyboardShortcut[]>(() => {
  const term = query.value.trim().toLowerCase()
  if (term.length === 0) return KEYBOARD_SHORTCUTS
  return KEYBOARD_SHORTCUTS.filter(
    shortcut => shortcut.label.toLowerCase().includes(term) || shortcut.group.toLowerCase().includes(term),
  )
})

const groups = computed<readonly { group: KeyboardShortcutGroup; shortcuts: readonly KeyboardShortcut[] }[]>(() =>
  KEYBOARD_SHORTCUT_GROUP_ORDER
    .map(group => ({ group, shortcuts: filtered.value.filter(shortcut => shortcut.group === group) }))
    .filter(entry => entry.shortcuts.length > 0),
)

function close(): void {
  emit('close')
}
</script>

<template>
  <GcModal :open="open" :title="copy.title" @close="close">
    <div class="flex w-gc-392 max-w-full min-w-0 flex-col gap-gc-12" data-ui="keyboard-shortcuts.body">
      <GcToolbar :label="copy.filterLabel" density="compact" bordered><template #start><GcSearchInput
        v-model="query" data-ui="keyboard-shortcuts.filter" :label="copy.filterLabel"
        :placeholder="copy.filterPlaceholder" autocomplete="off" spellcheck="false"
        class="w-full"
      /></template></GcToolbar>
      <GcEmptyState v-if="groups.length === 0" icon="keyboard" :line="copy.noMatches" role="status" data-ui="keyboard-shortcuts.empty" />
      <section v-for="entry in groups" :key="entry.group" data-ui="keyboard-shortcuts.group" class="flex flex-col gap-gc-6">
        <GcSectionHeader variant="eyebrow" as="h3" :title="entry.group" />
        <div v-for="shortcut in entry.shortcuts" :key="shortcut.id" data-ui="keyboard-shortcuts.row" class="flex items-center justify-between gap-gc-12 text-gc-12_5 text-tx2">
          <span>{{ shortcut.label }}</span>
          <span class="flex shrink-0 items-center gap-gc-4">
            <GcKeyCap v-for="(token, index) in keyboardShortcutChord(resolvedKeyboardShortcut(shortcut, settings.settings.keyboard.bindings), isMac)" :key="index" :token="token" />
          </span>
        </div>
      </section>
    </div>
  </GcModal>
</template>
