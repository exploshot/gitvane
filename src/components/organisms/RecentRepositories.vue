<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref } from 'vue'

import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import AheadBehind from '@/components/molecules/AheadBehind.vue'
import BranchChip from '@/components/molecules/BranchChip.vue'
import EmptyState from '@/components/molecules/EmptyState.vue'
import RepoCard from '@/components/molecules/RepoCard.vue'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { DASHBOARD_COPY, SHELL_COPY } from '@/constants/copy'
import { FIRST_REPOSITORY_INDEX, OPENED_DATE_FORMAT, RECENT_REPOSITORIES_PREVIEW } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

const repository = useRepositoryStore()
const shell = useShellStore()
const { repoPath, loadState, status, currentBranch } = storeToRefs(repository)
const { repositories, storageUnavailable } = storeToRefs(useRecentRepositories())
const showAll = ref(false)
const visibleRepositories = computed(() => showAll.value ? repositories.value : repositories.value.slice(0, RECENT_REPOSITORIES_PREVIEW))
const dateFormatter = new Intl.DateTimeFormat(undefined, OPENED_DATE_FORMAT)

function repositoryName(path: string): string {
  const segments = path.split(/[/\\]/).filter(Boolean)
  return segments.at(-1) ?? path
}

function openRepository(path: string): void {
  if (loadState.value === 'loading') return
  shell.setActiveView('repository')
  void repository.loadRepository(path)
}
</script>

<template>
  <section class="mt-gc-26">
    <div class="mb-gc-13 flex items-center">
      <GcSectionLabel :label="DASHBOARD_COPY.recent" />
      <button v-if="repositories.length > RECENT_REPOSITORIES_PREVIEW && !showAll" type="button" class="ml-auto text-gc-12 text-ac2 focus-visible:outline focus-visible:outline-ac" @click="showAll = true">
        {{ DASHBOARD_COPY.allRepositories }}
      </button>
    </div>
    <EmptyState v-if="repositories.length === 0" icon="folder" :line="DASHBOARD_COPY.noRecent" :detail="DASHBOARD_COPY.noRecentDetail" />
    <div v-else class="grid grid-cols-1 gap-gc-14 md:grid-cols-3">
      <RepoCard
        v-for="(recent, index) in visibleRepositories"
        :key="recent.path"
        :path="recent.path"
        :name="repositoryName(recent.path)"
        :opened-at="dateFormatter.format(recent.openedAt)"
        :opened-at-iso="new Date(recent.openedAt).toISOString()"
        :active="index === FIRST_REPOSITORY_INDEX && recent.path === repoPath && loadState === 'ready'"
        :disabled="loadState === 'loading'"
        @open="openRepository(recent.path)"
      >
        <template v-if="recent.path === repoPath && loadState === 'ready' && status?.head" #branch>
          <BranchChip :name="status.head" />
        </template>
        <template v-if="recent.path === repoPath && loadState === 'ready' && status" #status>
          <AheadBehind :ahead="currentBranch?.ahead" :behind="currentBranch?.behind" :changes="status.entries.length" />
          <span v-if="currentBranch && (currentBranch.ahead > 0 || currentBranch.behind > 0)" class="font-mono text-amber">{{ SHELL_COPY.changes(status.entries.length) }}</span>
        </template>
      </RepoCard>
    </div>
    <p v-if="storageUnavailable" role="status" class="mt-gc-12 text-gc-11_5 text-amber">{{ DASHBOARD_COPY.storageUnavailable }}</p>
  </section>
</template>
