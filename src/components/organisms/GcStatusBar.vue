<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed } from 'vue'
import { useWorkspaceStore } from '@/stores/workspace'
import { storeToRefs } from 'pinia'

import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcBackgroundTasks from '@/components/organisms/GcBackgroundTasks.vue'
import GcMessages from '@/components/organisms/GcMessages.vue'
import GcProfileWriterBadge from '@/components/molecules/GcProfileWriterBadge.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import { SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { isMacOsPlatform } from '@/composables/usePlatform'
import { keyboardShortcutChord, KEYBOARD_SHORTCUTS_COPY, OPEN_SHORTCUTS_MODAL_SHORTCUT, resolvedKeyboardShortcut } from '@/constants/keyboardShortcuts'
import { useProfileWriterStore } from '@/stores/profileWriter'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useSettingsStore } from '@/stores/settings'

const { displayRepositoryPath, loadState, status, currentBranch, branchLoadError, refreshError } = storeToRefs(useRepositoryStore())
const branchUnavailable = computed(() => loadState.value === 'error' || branchLoadError.value !== null
  || (refreshError.value !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(refreshError.value.code)))
const { state: profileWriterState } = storeToRefs(useProfileWriterStore())
const shell = useShellStore()
const { shortcutsModalOpen } = storeToRefs(shell)
const settings = useSettingsStore()
const shortcutsButtonLabel = computed(() => {
  const shortcut = resolvedKeyboardShortcut(OPEN_SHORTCUTS_MODAL_SHORTCUT, settings.settings.keyboard.bindings)
  return `${keyboardShortcutChord(shortcut, isMacOsPlatform()).join('')} ${KEYBOARD_SHORTCUTS_COPY.footerButtonLabel}`
})

function openShortcutsModal(): void {
  shortcutsModalOpen.value = true
}
const workspace = useWorkspaceStore()
const reviewTab = computed(() => shell.activeView === 'review' && workspace.activeTab?.kind === 'review' ? workspace.activeTab : null)
const reviewLabel = computed(() => {
  const tab = reviewTab.value
  if (tab === null) return null
  return tab.reviewSource === 'provider'
    ? `${tab.review.fullPath} · #${tab.review.number}`
    : tab.label
})

</script>

<template>
  <footer class="flex h-full items-center gap-[var(--gc-shell-statusbar-gap)] overflow-hidden whitespace-nowrap border-t border-bd bg-panel px-[var(--gc-shell-statusbar-padding-x)] text-gc-11_5 text-tx3">
    <span v-if="shell.activeView === 'home'" class="truncate">{{ SHELL_COPY.workspaceOverview }}</span>
    <span v-else-if="reviewLabel" class="truncate">{{ reviewLabel }}</span>
    <span v-else-if="branchUnavailable" class="truncate" />
    <template v-else-if="loadState === 'ready' && status !== null">
      <GcBranchChip v-if="status.head !== null" :name="status.head" />
      <span v-else-if="status.detached">{{ SHELL_COPY.detached }}</span>
      <GcAheadBehind :ahead="currentBranch?.ahead" :behind="currentBranch?.behind" :changes="status.entries.length" />
      <span v-if="currentBranch && (currentBranch.ahead > 0 || currentBranch.behind > 0)" class="font-mono text-amber">{{ SHELL_COPY.changes(status.entries.length) }}</span>
    </template>
    <span v-else class="truncate font-mono">{{ displayRepositoryPath ?? SHELL_COPY.noRepository }}</span>
    <GcBackgroundTasks />
    <GcMessages />
    <GcProfileWriterBadge v-if="profileWriterState !== null" :state="profileWriterState" />
    <span class="min-w-0 flex-1" aria-hidden="true" />
    <span class="font-mono">{{ SHELL_COPY.encoding }}</span>
    <GcButton size="text" variant="ghost" type="button" data-ui="status-bar.shortcuts" class="shrink-0 font-mono hover:text-tx" @click="openShortcutsModal">{{ shortcutsButtonLabel }}</GcButton>
  </footer>
</template>
