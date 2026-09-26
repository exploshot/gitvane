<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref } from 'vue'

import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcRepoCard from '@/components/molecules/GcRepoCard.vue'
import { useRepositoryStatusGroups } from '@/composables/useRepositoryStatusGroups'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { DASHBOARD_COPY, SHELL_COPY } from '@/constants/copy'
import { UI_LOCALE } from '@/constants/locale'
import { OPENED_DATE_FORMAT, RECENT_REPOSITORIES_PREVIEW } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'

const repository = useRepositoryStore()
const { openPath } = useRepositoryNavigation()
const { valid } = useRepositoryStatusGroups()
const { repoPath, loadState, status, currentBranch, stagingError } = storeToRefs(repository)
const { repositories, storageUnavailable } = storeToRefs(useRecentRepositories())
const showAll = ref(false)
const query = ref('')
const filteredRepositories = computed(() => repositories.value.filter((recent) => recent.path.toLocaleLowerCase().includes(query.value.toLocaleLowerCase())))
const visibleRepositories = computed(() => (showAll.value || query.value.length > 0) ? filteredRepositories.value : filteredRepositories.value.slice(0, RECENT_REPOSITORIES_PREVIEW))
const dateFormatter = new Intl.DateTimeFormat(UI_LOCALE, OPENED_DATE_FORMAT)

function repositoryName(path: string): string {
  const segments = path.split(/[/\\]/).filter(Boolean)
  return segments.at(-1) ?? path
}
</script>

<template>
  <GcCard class="overflow-hidden">
    <div class="flex items-center border-b border-bd px-gc-14 py-gc-12">
      <GcSectionLabel :label="WORKSPACE_COPY.recent" />
      <button v-if="repositories.length > RECENT_REPOSITORIES_PREVIEW && !showAll" type="button" class="ml-auto text-gc-12 text-ac2 focus-visible:outline focus-visible:outline-ac" @click="showAll = true">
        {{ DASHBOARD_COPY.allRepositories }}
      </button>
    </div>
    <div v-if="repositories.length > 0" class="border-b border-bd p-gc-10">
      <input v-model="query" type="search" :aria-label="WORKSPACE_COPY.filter" :placeholder="WORKSPACE_COPY.filter" class="h-gc-30 w-full rounded-gc-6 border border-bd bg-bg px-gc-10 text-gc-12 outline-none focus:border-ac">
    </div>
    <GcEmptyState v-if="repositories.length === 0" icon="folder" :line="DASHBOARD_COPY.noRecent" :detail="DASHBOARD_COPY.noRecentDetail" />
    <p v-else-if="visibleRepositories.length === 0" class="p-gc-14 text-gc-12 text-tx2">{{ WORKSPACE_COPY.noMatches }}</p>
    <div v-else class="divide-y divide-bd">
      <GcRepoCard
        v-for="recent in visibleRepositories"
        :key="recent.path"
        :path="recent.path"
        :name="repositoryName(recent.path)"
        :opened-at="dateFormatter.format(recent.openedAt)"
        :opened-at-iso="new Date(recent.openedAt).toISOString()"
        :active="recent.path === repoPath && loadState === 'ready'"
        :disabled="loadState === 'loading'"
        @open="openPath(recent.path)"
      >
        <template v-if="recent.path === repoPath && loadState === 'ready' && status?.head" #branch>
          <GcBranchChip :name="status.head" />
        </template>
        <template v-if="recent.path === repoPath && loadState === 'ready' && status && valid && !stagingError" #status>
          <GcAheadBehind :ahead="currentBranch?.ahead" :behind="currentBranch?.behind" :changes="status.entries.length" />
          <span v-if="currentBranch && (currentBranch.ahead > 0 || currentBranch.behind > 0)" class="font-mono text-amber">{{ SHELL_COPY.changes(status.entries.length) }}</span>
        </template>
        <template v-else-if="recent.path === repoPath && loadState === 'ready'" #status>
          <span class="text-amber">{{ WORKSPACE_COPY.unavailable }}</span>
        </template>
      </GcRepoCard>
    </div>
    <p class="border-t border-bd px-gc-14 py-gc-10 text-gc-10_5 text-tx3">{{ WORKSPACE_COPY.sourceScope }}</p>
    <p v-if="storageUnavailable" role="status" class="mt-gc-12 text-gc-11_5 text-amber">{{ DASHBOARD_COPY.storageUnavailable }}</p>
  </GcCard>
</template>
