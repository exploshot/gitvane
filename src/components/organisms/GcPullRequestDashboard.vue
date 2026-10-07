<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'
import GcPullRequestList from '@/components/organisms/GcPullRequestList.vue'
import { relativeLong } from '@/composables/useRelativeTime'
import { useDebouncedFn } from '@/composables/useDebouncedFn'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import {
  PR_DASHBOARD_COPY,
  PR_FILTER_PILLS,
  PR_SEARCH_DEBOUNCE_MS,
  PR_SORT_OPTIONS,
  PR_STALE_REASON_COPY,
  PR_SYNC_STATUS_COPY,
} from '@/constants/pullRequestDashboard'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import type { PrFilterPillId } from '@/constants/pullRequestDashboard'
import type { PrCacheFreshness, ProviderRepository } from '@/types/generated/bindings'

const props = defineProps<{ repository: ProviderRepository }>()

const store = usePullRequestDashboardStore()
const { filter, activeView, sort, syncState, syncError, freshness, syncUnsupported, syncStatus } = storeToRefs(store)
useBackgroundStatusTask({ kind: 'component-progress', active: () => syncState.value === 'syncing',
  subject: () => PR_DASHBOARD_COPY.syncing, identityKey: () => props.repository.remoteId,
  failure: () => syncError.value })

const searchDraft = ref('')
const debouncedSearch = useDebouncedFn((value: string) => { store.setSearchQuery(value) }, PR_SEARCH_DEBOUNCE_MS)

watch(() => props.repository, (repository) => { store.setRepository(repository) }, { immediate: true })

onMounted(() => { searchDraft.value = store.searchQuery })
watch(activeView, (view) => {
  if (view === null) return
  debouncedSearch.cancel()
  searchDraft.value = ''
}, { flush: 'sync' })
watch(searchDraft, (value) => {
  if (value === store.searchQuery) return
  debouncedSearch.run(value)
})

function selectFilter(id: PrFilterPillId): void {
  store.setFilter(id)
}

function selectSort(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const value = event.target.value
  const option = PR_SORT_OPTIONS.find(candidate => candidate.id === value)
  if (option !== undefined) store.setSort(option.id)
}

function freshnessLabel(value: PrCacheFreshness | null): string | null {
  if (value === null) return null
  switch (value.kind) {
    case 'fresh':
      return PR_DASHBOARD_COPY.fresh(relativeLong(value.fetchedAt, Date.now()))
    case 'stale': {
      const reason = PR_STALE_REASON_COPY[value.reason]
      if (value.fetchedAt === null) return PR_DASHBOARD_COPY.staleUnknown(reason)
      return PR_DASHBOARD_COPY.stale(relativeLong(value.fetchedAt, Date.now()), reason)
    }
    case 'offline':
      return null
  }
}

const freshnessText = computed(() => freshnessLabel(freshness.value))
const selectedPill = computed(() => activeView.value === null ? filter.value : null)
</script>

<template>
  <div class="pr-dashboard" data-ui="pull-request-dashboard">
    <GcWorkspaceToolbar class="pr-toolbar">
      <h1 class="pr-toolbar-heading">{{ PR_DASHBOARD_COPY.heading }}</h1>
      <label class="pr-search">
        <span class="sr-only">{{ PR_DASHBOARD_COPY.searchLabel }}</span>
        <GcIcon name="search" size="control" class="text-tx3" />
        <input v-model="searchDraft" type="search" :placeholder="PR_DASHBOARD_COPY.searchPlaceholder">
      </label>
      <div role="group" :aria-label="PR_DASHBOARD_COPY.filterLabel" class="pr-pills">
        <button
          v-for="pill in PR_FILTER_PILLS"
          :key="pill.id"
          type="button"
          class="pr-pill"
          :aria-pressed="selectedPill === pill.id"
          :class="selectedPill === pill.id ? 'pr-pill-active' : ''"
          @click="selectFilter(pill.id)"
        >
          {{ pill.label }}
        </button>
      </div>
      <label class="pr-sort">
        <span class="sr-only">{{ PR_DASHBOARD_COPY.sortLabel }}</span>
        <select :value="sort" @change="selectSort">
          <option v-for="option in PR_SORT_OPTIONS" :key="option.id" :value="option.id">{{ option.label }}</option>
        </select>
      </label>
      <GcButton :disabled="syncState === 'syncing'" @click="store.refresh()">
        <GcIcon name="spinner" size="control" :class="syncState === 'syncing' ? 'pr-spin' : ''" />
        {{ PR_DASHBOARD_COPY.sync }}
      </GcButton>
    </GcWorkspaceToolbar>
    <div class="pr-content">
      <p v-if="syncState === 'error'" role="alert" class="pr-sync-error">{{ syncError }}</p>
      <p v-else-if="syncUnsupported" role="status" class="pr-sync-error">{{ PR_DASHBOARD_COPY.syncUnsupported }}</p>
      <p v-else-if="syncStatus !== null && syncStatus !== 'complete'" role="status" class="pr-sync-error">{{ PR_SYNC_STATUS_COPY[syncStatus] }}</p>
      <p v-else-if="freshnessText !== null" role="status" class="pr-freshness">{{ freshnessText }}</p>
      <GcCard class="pr-card">
        <GcPullRequestList />
      </GcCard>
    </div>
  </div>
</template>

<style scoped>
.pr-dashboard { display: flex; flex-direction: column; height: 100%; min-height: 0; gap: var(--gc-island-gap); }
.pr-toolbar-heading { font-size: var(--gc-size-13); font-weight: 650; white-space: nowrap; }
.pr-toolbar { flex-wrap: wrap; }
.pr-content { display: flex; flex-direction: column; gap: var(--gc-island-gap); min-height: 0; flex: 1; overflow: hidden; }
.pr-card { display: flex; flex-direction: column; min-height: 0; flex: 1; overflow: hidden; }
.pr-search { display: flex; align-items: center; gap: var(--gc-size-6); flex: 1; min-width: 160px; border: 1px solid var(--gc-bd); border-radius: 7px; padding: 4px 10px; background: var(--gc-panel); }
.pr-search input { border: none; background: transparent; color: var(--gc-tx); min-width: 0; flex: 1; }
.pr-search input:focus { outline: none; }
.pr-pills { display: flex; gap: 6px; flex: none; }
.pr-pill { border: 1px solid var(--gc-bd); border-radius: 20px; padding: 4px 12px; font-size: 12px; color: var(--gc-tx3); background: transparent; }
.pr-pill-active { background: var(--gc-acbg); color: var(--gc-tx); border-color: var(--gc-ac); }
.pr-sort select { border: 1px solid var(--gc-bd); border-radius: 7px; background: var(--gc-panel); color: var(--gc-tx); padding: 5px 8px; font-size: 12px; }
.pr-sync-error { padding: 0 var(--gc-size-12); color: var(--gc-tx2); font-size: 13px; }
.pr-freshness { padding: 0 var(--gc-size-12); color: var(--gc-tx3); font-size: 12px; }
.pr-spin { animation: pr-spin 1s linear infinite; }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
@keyframes pr-spin { to { transform: rotate(360deg); } }
</style>
