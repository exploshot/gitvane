<script setup lang="ts">
import { computed } from 'vue'
import { useWorkspaceStore } from '@/stores/workspace'
import { storeToRefs } from 'pinia'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcBackgroundTasks from '@/components/molecules/GcBackgroundTasks.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import { SHELL_COPY } from '@/constants/copy'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import { repositoryBranchLabel } from '@/composables/repositoryBranchLabel'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import { keyboardShortcutChord, KEYBOARD_SHORTCUTS_COPY, OPEN_SHORTCUTS_MODAL_SHORTCUT } from '@/constants/keyboardShortcuts'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'

const { displayRepositoryPath, loadState, status, currentBranch, branchLoadError } = storeToRefs(useRepositoryStore())
const branchUnavailable = computed(() => loadState.value === 'error' || branchLoadError.value !== null)
const branchLabel = computed(() => repositoryBranchLabel(
  branchUnavailable.value,
  loadState.value === 'ready' && status.value !== null,
  status.value?.head ?? null,
  { unavailable: WORKBENCH_COPY.repositoryUnavailable, loading: WORKBENCH_COPY.repositoryLoading, detached: SHELL_COPY.detached },
))
const settings = useSettingsStore()
const shell = useShellStore()
const { sessionError, sessionNoticeDismissed } = storeToRefs(settings)
const { shortcutsModalOpen } = storeToRefs(shell)
const shortcutsButtonLabel = `${keyboardShortcutChord(OPEN_SHORTCUTS_MODAL_SHORTCUT, reservesMacOsChromeInset()).join('')} ${KEYBOARD_SHORTCUTS_COPY.footerButtonLabel}`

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

function openSessionSettings(): void {
  shell.openSettings()
}

</script>

<template>
  <footer class="flex h-full items-center gap-[var(--gc-shell-statusbar-gap)] overflow-hidden whitespace-nowrap border-t border-bd bg-panel px-[var(--gc-shell-statusbar-padding-x)] text-gc-11_5 text-tx3">
    <span v-if="shell.activeView === 'home'" class="truncate">{{ SHELL_COPY.workspaceOverview }}</span>
    <span v-else-if="reviewLabel" class="truncate">{{ reviewLabel }}</span>
    <span v-else-if="branchUnavailable" class="truncate">{{ branchLabel }}</span>
    <template v-else-if="loadState === 'ready' && status !== null">
      <GcBranchChip v-if="status.head !== null" :name="status.head" />
      <span v-else-if="status.detached">{{ SHELL_COPY.detached }}</span>
      <GcAheadBehind :ahead="currentBranch?.ahead" :behind="currentBranch?.behind" :changes="status.entries.length" />
      <span v-if="currentBranch && (currentBranch.ahead > 0 || currentBranch.behind > 0)" class="font-mono text-amber">{{ SHELL_COPY.changes(status.entries.length) }}</span>
    </template>
    <span v-else class="truncate font-mono">{{ displayRepositoryPath ?? SHELL_COPY.noRepository }}</span>
    <GcBackgroundTasks />
    <span v-if="sessionError !== null && !sessionNoticeDismissed" role="status" data-ui="session-degraded-notice" class="flex shrink-0 items-center gap-gc-7 text-amber">
      <GcIcon name="warning" size="status" />
      <span class="truncate" :title="sessionError">{{ SHELL_COPY.sessionDegraded }}</span>
      <button type="button" data-ui="session-degraded-action" class="underline hover:text-tx" @click="openSessionSettings">{{ SHELL_COPY.sessionDegradedAction }}</button>
      <button type="button" data-ui="session-degraded-dismiss" :aria-label="SHELL_COPY.dismiss" class="text-tx3 hover:text-tx" @click="settings.dismissSessionNotice()">
        <GcIcon name="close" size="tiny" />
      </button>
    </span>
    <span class="min-w-0 flex-1" aria-hidden="true" />
    <span class="font-mono">{{ SHELL_COPY.encoding }}</span>
    <button type="button" data-ui="status-bar.shortcuts" class="shrink-0 font-mono hover:text-tx" @click="openShortcutsModal">{{ shortcutsButtonLabel }}</button>
  </footer>
</template>
