<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'
import GcPullRequestList from '@/components/organisms/GcPullRequestList.vue'
import { relativeLong } from '@/composables/useRelativeTime'
import { useClock } from '@/composables/useClock'
import { useDebouncedFn } from '@/composables/useDebouncedFn'
import { PR_AUTO_SYNC } from '@/constants/pullRequestAutoSync'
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

const props = defineProps<{ repository: ProviderRepository; repoPath?: string | null }>()

const store = usePullRequestDashboardStore()
const { filter, activeView, sort, syncState, syncError, freshness, syncUnsupported, syncStatus } = storeToRefs(store)
const searchDraft = ref('')
const now = useClock()
const debouncedSearch = useDebouncedFn((value: string) => { store.setSearchQuery(value) }, PR_SEARCH_DEBOUNCE_MS)

watch(() => [props.repository, props.repoPath] as const, ([repository, repoPath]) => {
  store.setRepository(repository, repoPath ?? null)
}, { immediate: true })

let syncTimer: ReturnType<typeof setTimeout> | undefined
function scheduleAutomaticSync(): void {
  if (syncTimer !== undefined) clearTimeout(syncTimer)
  syncTimer = undefined
  if (document.visibilityState === 'hidden') return
  const due = store.nextAutomaticSyncAt()
  if (due === null) return
  const delay = Math.min(Math.max(due - Date.now(), PR_AUTO_SYNC.initialDelayMs), PR_AUTO_SYNC.maximumTimerDelayMs)
  syncTimer = setTimeout(() => { syncTimer = undefined; void store.autoRefresh(); scheduleAutomaticSync() }, delay)
}

watch(() => [store.repository, store.loadState, store.syncState, store.syncSchedules, store.providerPollIntervalsMs], scheduleAutomaticSync, { deep: true, flush: 'sync' })

function onFocus(): void { if (document.visibilityState !== 'hidden') void store.autoRefresh() }
function onVisibility(): void { scheduleAutomaticSync(); onFocus() }

onMounted(() => {
  searchDraft.value = store.searchQuery
  window.addEventListener('focus', onFocus)
  document.addEventListener('visibilitychange', onVisibility)
  scheduleAutomaticSync()
})
onBeforeUnmount(() => {
  if (syncTimer !== undefined) clearTimeout(syncTimer)
  window.removeEventListener('focus', onFocus)
  document.removeEventListener('visibilitychange', onVisibility)
  store.clearRepository()
})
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
      return PR_DASHBOARD_COPY.fresh(relativeLong(value.fetchedAt, now.value))
    case 'stale': {
      const reason = PR_STALE_REASON_COPY[value.reason]
      if (value.fetchedAt === null) return PR_DASHBOARD_COPY.staleUnknown(reason)
      return PR_DASHBOARD_COPY.stale(relativeLong(value.fetchedAt, now.value), reason)
    }
    case 'offline':
      return PR_DASHBOARD_COPY.offline
  }
}

const syncTooltip = computed(() => {
  const parts = [freshnessLabel(freshness.value) ?? PR_DASHBOARD_COPY.notSynced]
  if (syncState.value === 'syncing') parts.push(PR_DASHBOARD_COPY.syncing)
  if (syncError.value !== null) parts.push(syncError.value)
  if (syncUnsupported.value) parts.push(PR_DASHBOARD_COPY.syncUnsupported)
  if (syncStatus.value !== null && syncStatus.value !== 'complete') parts.push(PR_SYNC_STATUS_COPY[syncStatus.value])
  return parts.join('\n')
})
const syncIndicator = computed(() => syncState.value === 'error' || syncStatus.value === 'failed' || syncUnsupported.value
  ? 'error' : freshness.value?.kind === 'stale' || freshness.value?.kind === 'offline' || syncStatus.value === 'partial' ? 'stale' : 'idle')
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
      <GcTooltip v-slot="{ describedBy }" :text="syncTooltip">
        <GcButton data-ui="pull-request.sync" :disabled="syncState === 'syncing'" :aria-busy="syncState === 'syncing'" :aria-describedby="describedBy" @click="store.refresh()">
          <GcIcon v-if="syncState === 'syncing'" name="spinner" size="control" class="pr-spin motion-reduce:animate-none" />
          <span v-else-if="syncIndicator !== 'idle'" data-ui="pull-request.sync-indicator" class="pr-sync-dot" :class="syncIndicator === 'error' ? 'bg-red' : 'bg-amber'" />
          {{ PR_DASHBOARD_COPY.sync }}
        </GcButton>
      </GcTooltip>
    </GcWorkspaceToolbar>
    <div class="pr-content">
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
.pr-sync-dot { width: var(--gc-size-6); height: var(--gc-size-6); border-radius: var(--gc-round); }
.pr-spin { animation: pr-spin 1s linear infinite; }
@keyframes pr-spin { to { transform: rotate(360deg); } }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
</style>
