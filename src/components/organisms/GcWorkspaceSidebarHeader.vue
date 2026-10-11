<script setup lang="ts">
import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { EXPLORER_COPY } from '@/constants/explorer'
import { REPOSITORY_SURFACE_COPY } from '@/constants/repositoryView'
import { RELEASE_COPY } from '@/constants/releases'
import { SUBMODULE_COPY } from '@/constants/submodules'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'

defineProps<{
  collapsed: boolean
  displayRepositoryPath: string | null
  displayRepositoryName: string
  headTarget: string | null
  repoPath: string | null
  fetchPending: boolean
  remoteNames: string[]
  tagCount: number
  managingWorktrees: boolean
  submoduleState: SubmoduleLoadState
}>()
const emit = defineEmits<{
  toggleCollapsed: []
  createBranch: []
  fetchRemotes: []
  settings: []
  openRelease: []
  manageWorktrees: []
  reloadSubmodules: []
}>()
</script>

<template>
    <header class="flex h-gc-36 shrink-0 items-center gap-gc-4 border-b border-bd px-gc-5">
      <GcExplorerAction
        :label="collapsed ? EXPLORER_COPY.expand : EXPLORER_COPY.collapse"
        icon="chevron"
        icon-only
        :aria-expanded="!collapsed"
        data-ui="explorer-toggle-collapse"
        :class="collapsed ? '-rotate-90' : 'rotate-90'"
        @click="emit('toggleCollapsed')"
      />
      <template v-if="!collapsed">
        <span class="min-w-0 flex-1 truncate text-gc-12 font-semibold" :title="displayRepositoryPath ?? undefined">
          {{ displayRepositoryName }}
        </span>
        <div class="flex shrink-0 items-center gap-gc-2">
          <GcIconButton :label="EXPLORER_COPY.newBranch" icon="plus" :disabled="headTarget === null" data-ui="explorer-new-branch" @click="emit('createBranch')" />
          <GcIconButton :label="EXPLORER_COPY.fetchAll" icon="remote" :disabled="repoPath === null || fetchPending || remoteNames.length === 0" data-ui="explorer-fetch-all" @click="emit('fetchRemotes')" />
          <GcMenuButton :label="EXPLORER_COPY.moreActions" :disabled="repoPath === null" data-ui="explorer-more" trigger-class="h-gc-24 w-gc-24 rounded-gc-4 text-tx2 hover:bg-elev2" panel-class="min-w-gc-210">
            <GcIcon name="moreHorizontal" size="branch" />
            <template #panel>
              <GcButton unstyled type="button" role="menuitem" data-ui="explorer-settings" @click="emit('settings')">{{ EXPLORER_COPY.settings }}</GcButton>
              <GcButton unstyled type="button" role="menuitem" data-ui="explorer-release" :disabled="tagCount < 2" @click="emit('openRelease')">{{ RELEASE_COPY.open }}</GcButton>
              <GcButton unstyled type="button" role="menuitem" data-ui="explorer-more.manage-worktrees" @click="emit('manageWorktrees')">
                {{ managingWorktrees ? REPOSITORY_SURFACE_COPY.hideWorktrees : REPOSITORY_SURFACE_COPY.manageWorktrees }}
              </GcButton>
              <GcButton unstyled type="button" role="menuitem" data-ui="explorer-more.refresh-submodules" :disabled="submoduleState === 'loading'" @click="emit('reloadSubmodules')">{{ SUBMODULE_COPY.refresh }}</GcButton>
            </template>
          </GcMenuButton>
        </div>
      </template>
    </header>
</template>
