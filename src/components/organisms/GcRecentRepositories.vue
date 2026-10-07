<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, nextTick, ref, watch } from 'vue'

import GcCard from '@/components/atoms/GcCard.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcRepoCard from '@/components/molecules/GcRepoCard.vue'
import { useDashboardAttention } from '@/composables/useDashboardAttention'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { DASHBOARD_ATTENTION_COPY, DASHBOARD_CHECKED_TIME_FORMAT, DASHBOARD_ROW_COPY, WORKSPACE_COPY } from '@/constants/dashboard'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { DASHBOARD_COPY } from '@/constants/copy'
import { UI_LOCALE } from '@/constants/locale'
import { OPENED_DATE_FORMAT, RECENT_REPOSITORIES_PREVIEW } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useToastStore } from '@/stores/toasts'

const props = withDefaults(defineProps<{ attentionOnly?: boolean; attentionPaths?: readonly string[] }>(), { attentionOnly: false, attentionPaths: () => [] })
const emit = defineEmits<{ clearAttentionFilter: [] }>()
const repository = useRepositoryStore()
const recentStore = useRecentRepositories()
const { openPath } = useRepositoryNavigation()
const { repoPath, loadState } = storeToRefs(repository)
const { storageUnavailable } = storeToRefs(recentStore)
const dashboard = useDashboardRepositoriesStore()
const toasts = useToastStore()
const { valid, hasStatus, checking } = useDashboardAttention()
const attentionEmptyMessage = computed(() => valid.value ? DASHBOARD_ATTENTION_COPY.clear
  : hasStatus.value ? DASHBOARD_ATTENTION_COPY.partialClear : DASHBOARD_ATTENTION_COPY.unavailable)
const { rows: repositories, refreshing, statusIssues, statusIssueRequest } = storeToRefs(dashboard)
const showAll = ref(false)
const statusIssuesOnly = ref(false)
const heading = ref<HTMLElement | null>(null)
const repositoryList = ref<HTMLElement | null>(null)
const query = ref('')
const attentionPathSet = computed(() => new Set(props.attentionPaths))
const filteredRepositories = computed(() => {
  const search = query.value.trim().toLocaleLowerCase()
  return (statusIssuesOnly.value ? statusIssues.value : repositories.value)
    .filter((recent) => !props.attentionOnly || attentionPathSet.value.has(recent.path))
    .filter((recent) => recent.displayName.toLocaleLowerCase().includes(search) || recent.displayPath.toLocaleLowerCase().includes(search))
    .sort((left, right) => Number(right.path === repoPath.value) - Number(left.path === repoPath.value))
})
const visibleRepositories = computed(() => (showAll.value || statusIssuesOnly.value || props.attentionOnly || query.value.length > 0) ? filteredRepositories.value : filteredRepositories.value.slice(0, RECENT_REPOSITORIES_PREVIEW))
const dateFormatter = new Intl.DateTimeFormat(UI_LOCALE, OPENED_DATE_FORMAT)
const checkedFormatter = new Intl.DateTimeFormat(UI_LOCALE, DASHBOARD_CHECKED_TIME_FORMAT)

watch(statusIssueRequest, async () => {
  emit('clearAttentionFilter')
  statusIssuesOnly.value = true
  query.value = ''
  await nextTick()
  if (repositoryList.value !== null) repositoryList.value.scrollTop = 0
  heading.value?.focus()
  heading.value?.scrollIntoView({ block: 'nearest' })
})

watch(() => props.attentionOnly, async (enabled) => {
  if (!enabled) return
  statusIssuesOnly.value = false
  query.value = ''
  await nextTick()
  if (repositoryList.value !== null) repositoryList.value.scrollTop = 0
  heading.value?.focus()
})

function showAllRepositories(): void {
  emit('clearAttentionFilter')
  statusIssuesOnly.value = false
  showAll.value = true
  query.value = ''
}

async function removeRepository(path: string): Promise<void> {
  const removed = recentStore.removeRepository(path)
  if (removed === null) {
    if (recentStore.storageUnavailable) toasts.show({
      key: `recent-repository-remove:${path}`,
      kind: 'error',
      message: WORKSPACE_COPY.recentRemoveFailed,
    })
    return
  }
  await recentStore.flush()
  if (recentStore.storageUnavailable) {
    recentStore.rollbackFailedMutation(path, 'remove')
    toasts.show({ key: `recent-repository-remove:${path}`, kind: 'error', message: WORKSPACE_COPY.recentRemoveFailed })
    return
  }
  toasts.show({
    key: `recent-repository:${path}`,
    kind: 'success',
    message: WORKSPACE_COPY.recentRemoved,
    action: { label: DASHBOARD_ROW_COPY.undo, run: async () => {
      const restored = recentStore.restoreRepository(removed)
      await recentStore.flush()
      if (!restored || recentStore.storageUnavailable) {
        if (restored) recentStore.rollbackFailedMutation(path, 'record')
        toasts.show({ key: `recent-repository:${path}`, kind: 'error', message: WORKSPACE_COPY.recentRestoreFailed })
      }
    } },
  })
}

defineExpose({ showAllRepositories })
</script>

<template>
  <GcCard class="recent-repositories overflow-hidden">
    <div class="flex flex-wrap items-center gap-gc-12 px-gc-16 pt-gc-16 pb-gc-12">
      <h2 ref="heading" tabindex="-1" class="text-gc-13 font-semibold text-tx focus-visible:outline focus-visible:outline-ac">{{ WORKSPACE_COPY.recent }}</h2>
      <GcButton v-if="repositories.length > 0" variant="ghost" size="row" :disabled="refreshing" class="ml-auto gap-gc-6" @click="dashboard.refresh()">
        {{ WORKSPACE_COPY.refresh }}
      </GcButton>
      <button v-if="repositories.length > RECENT_REPOSITORIES_PREVIEW && !showAll && !statusIssuesOnly && !attentionOnly" type="button" class="text-gc-12 text-ac2 focus-visible:outline focus-visible:outline-ac" @click="showAllRepositories">
        {{ DASHBOARD_COPY.allRepositories }}
      </button>
    </div>
    <div v-if="repositories.length > 0" class="border-b border-bd2 px-gc-16 pb-gc-14">
      <input v-model="query" type="search" :aria-label="WORKSPACE_COPY.filter" :placeholder="WORKSPACE_COPY.filter" class="h-gc-32 w-full rounded-gc-6 border border-bd bg-bg px-gc-10 text-gc-12 text-tx placeholder:text-tx2 outline-none focus:border-ac">
      <div v-if="statusIssuesOnly || attentionOnly" class="mt-gc-8 flex flex-wrap items-center justify-between gap-gc-8 text-gc-12">
        <span class="repository-filter-chip">{{ attentionOnly ? WORKSPACE_COPY.attention : DASHBOARD_ATTENTION_COPY.statusFilter }} · {{ attentionOnly ? attentionPathSet.size : statusIssues.length }}</span>
        <button type="button" class="text-ac2 focus-visible:outline focus-visible:outline-ac" @click="showAllRepositories">{{ DASHBOARD_ATTENTION_COPY.clearStatusFilter }}</button>
      </div>
    </div>
    <GcEmptyState v-if="repositories.length === 0" icon="folder" :line="DASHBOARD_COPY.noRecent" :detail="DASHBOARD_COPY.noRecentDetail" />
    <div v-else-if="visibleRepositories.length === 0 && attentionOnly && checking" />
    <p v-else-if="visibleRepositories.length === 0" class="p-gc-14 text-gc-12 text-tx2">{{ statusIssuesOnly && statusIssues.length === 0 ? DASHBOARD_ATTENTION_COPY.statusFilterClear : attentionOnly && attentionPathSet.size === 0 ? attentionEmptyMessage : WORKSPACE_COPY.noMatches }}</p>
    <div v-else ref="repositoryList" class="repository-scroll divide-y divide-bd2 focus-visible:outline focus-visible:-outline-offset-2 focus-visible:outline-ac" role="region" :aria-label="WORKSPACE_COPY.recent" tabindex="0">
      <div aria-hidden="true" class="repository-column-labels">
        <span class="repository-identity-label">{{ DASHBOARD_ROW_COPY.repository }}</span>
        <span>{{ DASHBOARD_ROW_COPY.branch }}</span>
        <span>{{ DASHBOARD_ROW_COPY.changes }}</span>
        <span>{{ DASHBOARD_ROW_COPY.sync }}</span>
        <span class="text-right">{{ DASHBOARD_ROW_COPY.action }}</span>
      </div>
      <GcRepoCard
        v-for="recent in visibleRepositories"
        :key="recent.path"
        :path="recent.displayPath"
        :name="recent.displayName"
        :opened-at="dateFormatter.format(recent.openedAt)"
        :opened-at-iso="new Date(recent.openedAt).toISOString()"
        :active="recent.path === repoPath && loadState === 'ready'"
        :disabled="loadState === 'loading'"
        removable
        :status-tone="recent.phase !== 'ready' || recent.summary === null ? 'unknown' : recent.summary.conflicts > 0 ? 'conflicted' : recent.summary.dirty > 0 ? 'changed' : 'clean'"
        @open="openPath(recent.path)"
        @remove="removeRepository(recent.path)"
      >
        <template #branch>
          <template v-if="recent.summary">
            <span v-if="recent.summary.detached" class="text-amber">{{ WORKSPACE_COPY.detachedHead }}</span>
            <GcBranchChip v-else-if="recent.summary.head !== null" :name="recent.summary.head" class="repository-branch-chip max-w-full !text-tx2" />
            <span v-else class="text-tx2">{{ WORKSPACE_COPY.unbornHead }}</span>
          </template>
          <span v-else :aria-label="recent.phase === 'loading' ? DASHBOARD_ROW_COPY.unknown : WORKSPACE_COPY.unavailable" class="text-tx2">{{ DASHBOARD_ROW_COPY.unknown }}</span>
        </template>
        <template #changes>
          <template v-if="recent.summary">
            <span :class="recent.summary.dirty === 0 ? 'text-tx2' : 'text-amber'">{{ recent.summary.dirty === 0 ? (recent.phase === 'ready' ? WORKSPACE_COPY.cleanSummary : WORKSPACE_COPY.previousClean) : WORKSPACE_COPY.changedFiles(recent.summary.dirty) }}</span>
            <span v-if="recent.summary.conflicts > 0" class="text-red">{{ WORKSPACE_COPY.conflictFiles(recent.summary.conflicts) }}</span>
          </template>
          <span v-else :aria-label="recent.phase === 'loading' ? DASHBOARD_ROW_COPY.unknown : WORKSPACE_COPY.unavailable" class="text-tx2">{{ DASHBOARD_ROW_COPY.unknown }}</span>
        </template>
        <template #sync>
          <template v-if="recent.summary?.tracking === 'upstream'">
            <span v-if="recent.summary.ahead !== null && recent.summary.ahead > 0" class="text-tx2">{{ WORKSPACE_COPY.ahead(recent.summary.ahead) }}</span>
            <span v-if="recent.summary.behind !== null && recent.summary.behind > 0" class="text-tx2">{{ WORKSPACE_COPY.behind(recent.summary.behind) }}</span>
            <span v-if="recent.summary.ahead === 0 && recent.summary.behind === 0" class="text-tx2">{{ recent.phase === 'ready' ? DASHBOARD_ROW_COPY.synchronized : DASHBOARD_ROW_COPY.previouslySynchronized }}</span>
          </template>
          <span v-else-if="recent.summary?.tracking === 'none'" class="text-tx2">{{ WORKSPACE_COPY.noUpstream }}</span>
          <span v-else :aria-label="recent.phase === 'loading' ? DASHBOARD_ROW_COPY.unknown : WORKSPACE_COPY.branchUnavailable" class="text-tx2">{{ DASHBOARD_ROW_COPY.unknown }}</span>
        </template>
        <template #status>
          <span v-if="recent.message && recent.phase !== 'loading'" :title="recent.detail ?? undefined" :class="recent.phase === 'stale' || recent.phase === 'unavailable' ? 'text-amber' : 'text-tx2'">{{ recent.message }}</span>
        </template>
        <template #freshness>
          <time v-if="recent.checkedAt !== null" :datetime="new Date(recent.checkedAt).toISOString()" class="text-tx2">{{ WORKSPACE_COPY.checked(checkedFormatter.format(recent.checkedAt)) }}</time>
          <span v-else-if="recent.source === 'open' && recent.phase === 'ready'" class="text-tx2">{{ DASHBOARD_ROW_COPY.openTab }}</span>
        </template>
      </GcRepoCard>
    </div>
    <p v-if="storageUnavailable" role="status" class="border-t border-bd px-gc-16 py-gc-12 text-gc-12 text-amber">{{ DASHBOARD_COPY.storageUnavailable }}</p>
  </GcCard>
</template>

<style scoped>
.recent-repositories { display: flex; flex: 1; flex-direction: column; width: 100%; min-width: 0; min-height: 0; max-height: 100%; border-color: var(--gc-bd2); container-type: inline-size; container-name: recent-repositories; --gc-dashboard-row-columns: minmax(0, 2.4fr) minmax(0, 1fr) minmax(0, 1fr) minmax(0, 1.2fr) var(--gc-size-96); }
.recent-repositories > :not(.repository-scroll) { flex-shrink: 0; }
.repository-scroll { min-height: 0; overflow: auto; overscroll-behavior: contain; scrollbar-gutter: stable; background: linear-gradient(var(--gc-island-background), var(--gc-island-background)) center top / 100% var(--gc-size-16) local no-repeat, linear-gradient(var(--gc-island-background), var(--gc-island-background)) center bottom / 100% var(--gc-size-16) local no-repeat, linear-gradient(var(--gc-bd2), transparent) center top / 100% var(--gc-size-12) scroll no-repeat, linear-gradient(transparent, var(--gc-bd2)) center bottom / 100% var(--gc-size-12) scroll no-repeat; }
.repository-column-labels { display: none; }
.repository-branch-chip { border: var(--gc-size-1) solid var(--gc-bd2); border-radius: var(--gc-size-12); background: var(--gc-elev); padding: var(--gc-size-4) var(--gc-size-8); }
.repository-filter-chip { display: inline-flex; align-items: center; border: var(--gc-size-1) solid var(--gc-bd2); border-radius: var(--gc-size-12); background: var(--gc-elev); padding: var(--gc-size-4) var(--gc-size-8); color: var(--gc-amber); }

@container recent-repositories (min-width: 52rem) {
  .repository-column-labels { position: sticky; top: 0; z-index: 1; display: grid; grid-template-columns: var(--gc-dashboard-row-columns); gap: var(--gc-size-16); padding: var(--gc-size-8) var(--gc-size-16); background: var(--gc-island-background); color: var(--gc-tx2); font-size: var(--gc-size-11); }
  .repository-identity-label { padding-left: calc(var(--gc-size-18) + var(--gc-size-12)); }
}
</style>
