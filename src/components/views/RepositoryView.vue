<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcRebasePreview from '@/components/molecules/GcRebasePreview.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import { useClock } from '@/composables/useClock'
import { CONFLICT_COPY } from '@/constants/conflict'
import { REPOSITORY_SURFACES, REPOSITORY_SURFACE_COPY } from '@/constants/repositoryView'
import type { RepositorySurface } from '@/constants/repositoryView'
import { useRepositoryStore } from '@/stores/repository'

const { repoPath, selectedSha } = storeToRefs(useRepositoryStore())
const surface = ref<RepositorySurface>('graph')
const managingWorktrees = ref(false)
const now = useClock()
</script>

<template>
  <div class="flex h-full min-h-0 w-full flex-col">
    <nav :aria-label="REPOSITORY_SURFACE_COPY.navigation" class="flex shrink-0 items-center gap-gc-8 border-b border-bd bg-topbar px-gc-12 py-gc-8">
      <GcButton
        v-for="destination in REPOSITORY_SURFACES" :key="destination.id"
        :data-repository-surface="destination.id" :aria-pressed="surface === destination.id"
        :variant="surface === destination.id ? 'primary' : 'secondary'"
        @click="surface = destination.id"
      >
        <GcIcon :name="destination.icon" size="control" />
        {{ destination.label }}
      </GcButton>
    </nav>
    <div v-if="surface === 'graph'" class="flex min-h-0 flex-1">
      <GcWorkspaceSidebar :managing-worktrees="managingWorktrees" @manage-worktrees="managingWorktrees = !managingWorktrees">
        <template v-if="managingWorktrees" #worktrees><GcWorktreeManager /></template>
      </GcWorkspaceSidebar>
      <GcCommitGraphPanel :now="now" />
      <GcCommitDetailPanel v-if="selectedSha !== null" :now="now" />
      <aside v-else class="flex w-gc-392 shrink-0 flex-col gap-gc-12 overflow-y-auto border-l border-bd bg-panel p-gc-12">
        <GcRepositoryStatusPanel />
        <GcDiffViewer />
      </aside>
    </div>
    <div v-else-if="surface === 'rebase'" class="flex min-h-0 flex-1">
      <div class="scz min-w-0 flex-1 overflow-y-auto px-gc-22 py-gc-18"><GcRebasePanel /></div>
      <aside class="scz w-gc-392 shrink-0 overflow-y-auto border-l border-bd bg-panel">
        <GcRebasePreview />
      </aside>
    </div>
    <GcConflictResolutionPanel
      v-else :repo-path="repoPath"
      :our-label="CONFLICT_COPY.sides.ours" :their-label="CONFLICT_COPY.sides.theirs"
    />
  </div>
</template>
