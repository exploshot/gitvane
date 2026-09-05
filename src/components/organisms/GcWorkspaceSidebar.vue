<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import AheadBehind from '@/components/molecules/AheadBehind.vue'
import EmptyState from '@/components/molecules/EmptyState.vue'
import GcWorkspaceRow from '@/components/molecules/GcWorkspaceRow.vue'
import GcWorkspaceSection from '@/components/molecules/GcWorkspaceSection.vue'
import { REPOSITORY_SURFACE_COPY } from '@/constants/repositoryView'
import { REPOSITORY_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'

withDefaults(defineProps<{ managingWorktrees?: boolean }>(), { managingWorktrees: false })
const emit = defineEmits<{ manageWorktrees: [] }>()

const store = useRepositoryStore()
const {
  repoPath, repositoryName, localBranches, remoteBranches, remoteNames, tags, stashes, worktreeRows,
} = storeToRefs(store)

watch(repoPath, () => { void store.loadWorktrees() }, { immediate: true })
</script>

<template>
  <aside class="flex w-gc-258 shrink-0 flex-col overflow-y-auto border-r border-bd bg-panel">
    <header class="flex flex-col gap-gc-2 border-b border-bd px-gc-12 py-gc-12">
      <GcSectionLabel :label="REPOSITORY_COPY.workspace" />
      <p class="truncate text-gc-13 font-semibold text-tx">
        {{ repositoryName ?? REPOSITORY_COPY.noRepositoryOpen }}
      </p>
    </header>

    <GcWorkspaceSection :label="REPOSITORY_COPY.local" :meta="REPOSITORY_COPY.countMeta(localBranches.length)">
      <EmptyState v-if="localBranches.length === 0" icon="branch" :line="REPOSITORY_COPY.noBranches" />
      <GcWorkspaceRow
        v-for="branch in localBranches"
        :key="branch.fullName"
        :label="branch.name"
        icon="branch"
        :tone="branch.isHead ? 'current' : 'muted'"
        :state="branch.isHead ? 'current' : 'default'"
      >
        <AheadBehind :ahead="branch.ahead" :behind="branch.behind" />
      </GcWorkspaceRow>
    </GcWorkspaceSection>

    <GcWorkspaceSection
      :label="REPOSITORY_COPY.remotes"
      :meta="remoteNames.length === 0 ? undefined : REPOSITORY_COPY.remoteMeta(remoteNames)"
    >
      <EmptyState v-if="remoteBranches.length === 0" icon="remote" :line="REPOSITORY_COPY.noRemotes" />
      <GcWorkspaceRow
        v-for="branch in remoteBranches"
        :key="branch.fullName"
        :label="branch.name"
        icon="remote"
        tone="accent"
      />
    </GcWorkspaceSection>

    <GcWorkspaceSection
      :label="REPOSITORY_COPY.worktrees"
      :meta="REPOSITORY_COPY.countMeta(worktreeRows.length)"
      emphasis
    >
      <GcButton :aria-expanded="managingWorktrees === true" data-manage-worktrees @click="emit('manageWorktrees')">
        {{ managingWorktrees ? REPOSITORY_SURFACE_COPY.hideWorktrees : REPOSITORY_SURFACE_COPY.manageWorktrees }}
      </GcButton>
      <slot name="worktrees">
        <EmptyState v-if="worktreeRows.length === 0" icon="worktree" :line="REPOSITORY_COPY.noWorktrees" />
        <GcWorkspaceRow
          v-for="row in worktreeRows"
          :key="row.worktree.path"
          :label="row.worktree.branchName ?? row.worktree.path"
          icon="worktree"
          :tone="row.state?.isCurrent === true ? 'current' : 'muted'"
          :state="row.state?.isCurrent === true ? 'current' : 'default'"
        />
      </slot>
    </GcWorkspaceSection>

    <GcWorkspaceSection :label="REPOSITORY_COPY.tags" :meta="REPOSITORY_COPY.countMeta(tags.length)">
      <EmptyState v-if="tags.length === 0" icon="tag" :line="REPOSITORY_COPY.noTags" />
      <GcWorkspaceRow v-for="tag in tags" :key="tag.fullName" :label="tag.name" icon="tag" tone="tag" />
    </GcWorkspaceSection>

    <GcWorkspaceSection :label="REPOSITORY_COPY.stashes" :meta="REPOSITORY_COPY.countMeta(stashes.length)">
      <EmptyState
        v-if="stashes.length === 0"
        icon="stash"
        :line="REPOSITORY_COPY.noStashes"
        :detail="REPOSITORY_COPY.noStashCommand"
      />
      <GcWorkspaceRow v-for="stash in stashes" :key="stash" :label="stash" icon="stash" />
    </GcWorkspaceSection>
  </aside>
</template>
