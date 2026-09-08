<script setup lang="ts">
import { computed } from 'vue'
import { useWorkspaceStore } from '@/stores/workspace'
import { storeToRefs } from 'pinia'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { INDEX_COPY } from '@/constants/indexedHistory'
import { useHistoryProgressStore } from '@/stores/historyProgress'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import { SHELL_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'

const { repoPath, loadState, status, currentBranch, watchStatus } = storeToRefs(useRepositoryStore())
const settings = useSettingsStore()
const shell = useShellStore()
const { sessionError } = storeToRefs(settings)
const workspace = useWorkspaceStore()
const reviewTab = computed(() => shell.activeView === 'review' && workspace.activeTab?.kind === 'review' ? workspace.activeTab : null)

const historyProgress = useHistoryProgressStore()
const indexing = computed(() => {
  if (shell.activeView !== 'repository' || repoPath.value === null) return null
  const progress = historyProgress.repositories[repoPath.value]
  return progress !== undefined && !progress.isComplete && !progress.failed ? progress : null
})
const indexingPercent = computed(() => {
  const progress = indexing.value
  if (progress === null || progress.totalCount === null || progress.totalCount <= 0) return null
  return Math.min(100, Math.floor(progress.indexedCount / progress.totalCount * 100))
})
const indexingDescription = computed(() => {
  const progress = indexing.value
  if (progress === null) return ''
  const total = progress.totalCount
  return `${progress.indexedCount.toLocaleString()}${total !== null && total > 0 ? ` / ${total.toLocaleString()}` : ''} ${INDEX_COPY.indexed}. ${INDEX_COPY.indexingDetail}`
})

function openSessionSettings(): void {
  shell.openSettings()
}

function watchStatusLabel(): string {
  if (watchStatus.value.kind === 'active') return SHELL_COPY.watchActive
  if (watchStatus.value.kind === 'starting') return SHELL_COPY.watchStarting
  return SHELL_COPY.watchPolling
}
</script>

<template>
  <footer class="flex h-full items-center gap-[var(--gc-shell-statusbar-gap)] overflow-hidden whitespace-nowrap border-t border-bd bg-panel px-[var(--gc-shell-statusbar-padding-x)] text-gc-11_5 text-tx3">
    <span v-if="reviewTab" class="truncate">{{ reviewTab.review.fullPath }} · #{{ reviewTab.review.number }}</span>
    <template v-else-if="loadState === 'ready' && status !== null">
      <GcBranchChip v-if="status.head !== null" :name="status.head" />
      <span v-else-if="status.detached">{{ SHELL_COPY.detached }}</span>
      <GcAheadBehind :ahead="currentBranch?.ahead" :behind="currentBranch?.behind" :changes="status.entries.length" />
      <span v-if="currentBranch && (currentBranch.ahead > 0 || currentBranch.behind > 0)" class="font-mono text-amber">{{ SHELL_COPY.changes(status.entries.length) }}</span>
    </template>
    <span v-else class="truncate font-mono">{{ repoPath ?? SHELL_COPY.noRepository }}</span>
    <span v-if="!reviewTab && repoPath !== null && watchStatus.kind !== 'idle'" class="truncate" :title="watchStatus.message" :aria-label="watchStatus.message">{{ watchStatusLabel() }}</span>
    <span v-if="sessionError !== null" role="status" data-ui="session-degraded-notice" class="flex shrink-0 items-center gap-gc-7 text-amber">
      <GcIcon name="warning" size="status" />
      <span class="truncate" :title="sessionError">{{ SHELL_COPY.sessionDegraded }}</span>
      <button type="button" data-ui="session-degraded-action" class="underline hover:text-tx" @click="openSessionSettings">{{ SHELL_COPY.sessionDegradedAction }}</button>
      <button type="button" data-ui="session-degraded-dismiss" :aria-label="SHELL_COPY.dismiss" class="text-tx3 hover:text-tx" @click="settings.clearSessionError()">
        <GcIcon name="close" size="tiny" />
      </button>
    </span>
    <GcTooltip v-if="indexing !== null" v-slot="{ describedBy }" :text="indexingDescription" trigger-class="shrink-0">
      <span tabindex="0" role="progressbar" :aria-label="INDEX_COPY.indexing" :aria-describedby="describedBy"
        :aria-valuemin="0" :aria-valuemax="100" :aria-valuenow="indexingPercent ?? undefined" :aria-valuetext="indexingDescription"
        data-ui="history-index-progress" class="inline-flex items-center gap-gc-7">
        <span class="h-1 w-16 overflow-hidden rounded-full bg-bd" aria-hidden="true">
          <span class="block h-full rounded-full bg-ac" :class="indexingPercent === null ? 'motion-safe:animate-pulse' : ''"
            :style="{ width: indexingPercent === null ? '35%' : `${indexingPercent}%` }" />
        </span>
        <span class="font-mono">{{ indexingPercent === null ? INDEX_COPY.indexing : `${indexingPercent}%` }}</span>
      </span>
    </GcTooltip>
    <span class="ml-auto font-mono">{{ SHELL_COPY.encoding }}</span>
  </footer>
</template>
