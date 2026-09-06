<script setup lang="ts">
import { storeToRefs } from 'pinia'

import AheadBehind from '@/components/molecules/AheadBehind.vue'
import BranchChip from '@/components/molecules/BranchChip.vue'
import { repositoryWatchStatus } from '@/composables/useRepositoryWatch'
import { SHELL_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'

const { repoPath, loadState, status, currentBranch } = storeToRefs(useRepositoryStore())
</script>

<template>
  <footer class="flex h-full items-center gap-gc-14 overflow-hidden whitespace-nowrap border-t border-bd bg-panel px-gc-14 text-gc-11_5 text-tx3">
    <template v-if="loadState === 'ready' && status !== null">
      <BranchChip v-if="status.head !== null" :name="status.head" />
      <span v-else-if="status.detached">{{ SHELL_COPY.detached }}</span>
      <AheadBehind :ahead="currentBranch?.ahead" :behind="currentBranch?.behind" :changes="status.entries.length" />
      <span v-if="currentBranch && (currentBranch.ahead > 0 || currentBranch.behind > 0)" class="font-mono text-amber">{{ SHELL_COPY.changes(status.entries.length) }}</span>
    </template>
    <span v-else class="truncate font-mono">{{ repoPath ?? SHELL_COPY.noRepository }}</span>
    <span v-if="repoPath !== null && repositoryWatchStatus.kind !== 'idle'" class="truncate" :title="repositoryWatchStatus.message" :aria-label="repositoryWatchStatus.message">{{ repositoryWatchStatus.kind === 'active' ? 'Live updates' : repositoryWatchStatus.kind === 'starting' ? 'Connecting updates…' : 'Periodic updates' }}</span>
    <span class="ml-auto font-mono">{{ SHELL_COPY.encoding }}</span>
  </footer>
</template>
