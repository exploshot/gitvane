<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { retryCredentialStore } from '@/api/credentialStore'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import GcPullRequestRow from '@/components/molecules/GcPullRequestRow.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { onTablistKeydown } from '@/composables/useTablistKeyboard'
import { relativeShort } from '@/composables/useRelativeTime'
import { LOCAL_PULL_REQUEST_COPY, LOCAL_PULL_REQUEST_MIN_BRANCHES } from '@/constants/localPullRequests'
import {
  PR_INBOX_BUCKET_COPY,
  PR_INBOX_BUCKETS,
  PR_INBOX_COPY as copy,
  PR_INBOX_FILTER_NAME_MAX_LENGTH,
  PR_INBOX_FILTER_TEXT_MAX_LENGTH,
  PR_INBOX_OVERSCAN_ROWS,
  PR_INBOX_ROW_HEIGHT_PX,
} from '@/constants/pullRequestInbox'
import { useProvidersStore } from '@/stores/providers'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { prInboxFilterFromFields, usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import type { PrInboxAccountStatus } from '@/types/generated/bindings'

const store = usePullRequestInboxStore()
const emit = defineEmits<{ 'create-local': [] }>()
const localPullRequests = useLocalPullRequestsStore()
const repository = useRepositoryStore()
const shell = useShellStore()
const workspace = useWorkspaceStore()
const localSelected = ref(false)
const filtersOpen = ref(false)
const {
  bucket, rows, counts, loading, error, errorCode, statusRefreshError, accountStatuses, neverSyncedAccounts, failedAccounts,
  accountTruncated, filter, filterFields, savedFilterId, savedFilters, pendingSaveCount,
  hiddenCount,
} = storeToRefs(store)
const providerStore = useProvidersStore()
const { accounts, accountsLoading } = storeToRefs(providerStore)
const providerCredentialUnavailable = computed(() => providerStore.accountLoadCode === CREDENTIAL_STORE_UNAVAILABLE_CODE
  || providerStore.unavailable.some(account => 'errorCode' in account && account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE))
const allCount = computed(() => {
  if (bucket.value === null) return rows.value.length
  const identities = PR_INBOX_BUCKETS.flatMap(entry => store.pages[entry]?.items ?? [])
    .map(row => JSON.stringify([row.providerAccountId, row.repositoryRemoteId, row.pullRequest.remotePullRequestId]))
  return new Set(identities).size
})
function selectProvider(selected: typeof bucket.value): void {
  localSelected.value = false
  void store.selectBucket(selected)
}
function openLocal(id: string, title: string): void {
  const path = repository.repoPath
  if (path === null) return
  workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: id }, title)
  shell.navigate({ view: 'review', surface: shell.repositorySurface })
}
useBackgroundStatusTask({ kind: 'component-progress', active: () => loading.value,
  subject: () => copy.loading, failure: () => error.value,
  cancelled: () => errorCode.value === CREDENTIAL_STORE_UNAVAILABLE_CODE })

const titleText = ref('')
const repositoryText = ref('')
const includeDrafts = ref(true)
const filterName = ref('')

watch([filter, filterFields], () => {
  titleText.value = filterFields.value?.title ?? ''
  repositoryText.value = filterFields.value?.repository ?? ''
  includeDrafts.value = filter.value.includeDrafts
}, { immediate: true })

watch(() => accounts.value.map((account) => account.connectionId).join(), () => { void store.load() })

onMounted(() => { void store.initialize() })

const inboxRows = computed(() => rows.value)
const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(
  inboxRows, PR_INBOX_ROW_HEIGHT_PX, PR_INBOX_OVERSCAN_ROWS,
)

const activeFilterChips = computed(() => {
  const fields = filterFields.value
  if (fields === null) return [{ id: 'unsupported' as const, label: copy.unsupportedFilterChip }]
  const chips: { id: 'title' | 'repository' | 'drafts'; label: string }[] = []
  if (fields.title.length > 0) chips.push({ id: 'title', label: copy.titleFilterChip(fields.title) })
  if (fields.repository.length > 0) chips.push({ id: 'repository', label: copy.repositoryFilterChip(fields.repository) })
  if (!filter.value.includeDrafts) chips.push({ id: 'drafts', label: copy.draftsExcludedFilterChip })
  return chips
})
const activeFilterCount = computed(() => activeFilterChips.value.length)
const hasUnavailableResults = computed(() =>
  failedAccounts.value.length > 0 || neverSyncedAccounts.value.length > 0 || accountTruncated.value)
const displayedError = computed(() => error.value ?? statusRefreshError.value)
const teamStatuses = computed(() => accountStatuses.value.filter((status) =>
  (bucket.value === null || status.bucket === bucket.value) && status.teamMembership !== null && status.teamMembership !== undefined))

function accountLabel(connectionId: string): string | undefined {
  return accounts.value.find((account) => account.connectionId === connectionId)?.login
}

function teamLine(status: PrInboxAccountStatus): string {
  const membership = status.teamMembership
  if (membership === null || membership === undefined) return ''
  switch (membership.kind) {
    case 'current': return copy.teamCurrent(membership.teams)
    case 'refreshed': return copy.teamRefreshed(membership.teams)
    case 'refreshFailed': return copy.teamRefreshFailed
    case 'unavailable': return copy.teamUnavailable
  }
}

function updatedLabel(updatedAt: number): string {
  return relativeShort(updatedAt, Date.now())
}

function removeFilter(id: 'title' | 'repository' | 'drafts' | 'unsupported'): void {
  const fields = filterFields.value
  if (id === 'unsupported' || fields === null) {
    titleText.value = ''
    repositoryText.value = ''
    includeDrafts.value = true
    clearFilter()
    return
  }
  if (id === 'title') titleText.value = ''
  if (id === 'repository') repositoryText.value = ''
  if (id === 'drafts') includeDrafts.value = true
  void store.applyFilter(prInboxFilterFromFields({
    title: id === 'title' ? '' : fields.title,
    repository: id === 'repository' ? '' : fields.repository,
  }, id === 'drafts' ? true : filter.value.includeDrafts))
}

function applyFilter(): void {
  void store.applyFilter(prInboxFilterFromFields({ title: titleText.value, repository: repositoryText.value }, includeDrafts.value))
}

function clearFilter(): void {
  void store.applyFilter(prInboxFilterFromFields({ title: '', repository: '' }, true))
}

function selectSaved(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const id = event.target.value
  void store.selectSavedFilter(id.length > 0 ? id : null)
}

async function saveFilter(): Promise<void> {
  const name = filterName.value
  const selectionRevision = store.selectionRevision
  const saving = store.saveFilter(name)
  const saveRevision = store.saveRevision
  await saving
  if (
    store.error === null &&
    store.selectionRevision === selectionRevision &&
    store.saveRevision === saveRevision &&
    filterName.value === name
  ) filterName.value = ''
}
</script>

<template>
  <section class="pr-inbox" data-ui="pr-inbox">
    <div class="pr-inbox-toolbar">
      <span class="pr-inbox-title" aria-hidden="true">{{ copy.tabs }}</span>
      <div role="tablist" :aria-label="copy.tabs" class="pr-inbox-tabs" @keydown="onTablistKeydown">
        <button
          type="button"
          role="tab"
          data-ui="pr-inbox.bucket"
          data-bucket="all"
          :aria-selected="!localSelected && bucket === null"
          :tabindex="!localSelected && bucket === null ? 0 : -1"
          class="pr-inbox-tab focus-visible:outline focus-visible:outline-ac"
          :class="!localSelected && bucket === null ? 'bg-acbg' : ''"
          @click="selectProvider(null)"
        >{{ copy.allBuckets }} <span data-ui="pr-inbox.count" class="text-tx3">{{ allCount }}</span></button>
        <button
          v-for="entry in PR_INBOX_BUCKETS"
          :key="entry"
          type="button"
          role="tab"
          data-ui="pr-inbox.bucket"
          :data-bucket="entry"
          :aria-selected="!localSelected && entry === bucket"
          :tabindex="!localSelected && entry === bucket ? 0 : -1"
          class="pr-inbox-tab focus-visible:outline focus-visible:outline-ac"
          :class="!localSelected && entry === bucket ? 'bg-acbg' : ''"
          @click="selectProvider(entry)"
        >
          {{ PR_INBOX_BUCKET_COPY[entry] }}
          <span v-if="counts[entry] !== null" data-ui="pr-inbox.count" class="text-tx3">{{ counts[entry] }}</span>
        </button>
        <button type="button" role="tab" data-ui="pr-inbox.bucket" data-bucket="local"
          :aria-selected="localSelected" :tabindex="localSelected ? 0 : -1"
          class="pr-inbox-tab focus-visible:outline focus-visible:outline-ac"
          :class="localSelected ? 'bg-acbg' : ''" @click="localSelected = true">
          {{ copy.localScope }} <span data-ui="pr-inbox.count" class="text-tx3">{{ localPullRequests.records.length }}</span>
        </button>
      </div>
      <label v-if="!localSelected && accounts.length > 0" class="pr-inbox-saved"><span>{{ copy.savedFilters }}</span>
        <select data-ui="pr-inbox.saved-filters" :value="savedFilterId ?? ''" @change="selectSaved">
          <option value="">{{ copy.noSavedFilter }}</option>
          <option v-for="saved in savedFilters" :key="saved.id" :value="saved.id">{{ saved.name }}</option>
        </select>
      </label>
      <div v-if="!localSelected && accounts.length > 0" class="pr-inbox-filters">
        <GcButton data-ui="pr-inbox.filters-toggle" size="row" :aria-expanded="filtersOpen" @click="filtersOpen = !filtersOpen"><GcIcon name="filter" size="control" />{{ copy.filters }}<span v-if="activeFilterCount > 0" class="pr-inbox-filter-count">{{ activeFilterCount }}</span></GcButton>
        <form v-show="filtersOpen" class="pr-inbox-filter-panel" data-ui="pr-inbox.filter" @submit.prevent="applyFilter">
          <label class="pr-inbox-field">{{ copy.filterTitle }}<input v-model="titleText" data-ui="pr-inbox.filter-title" :maxlength="PR_INBOX_FILTER_TEXT_MAX_LENGTH" spellcheck="false"></label>
          <label class="pr-inbox-field">{{ copy.filterRepository }}<input v-model="repositoryText" data-ui="pr-inbox.filter-repository" :maxlength="PR_INBOX_FILTER_TEXT_MAX_LENGTH" spellcheck="false"></label>
          <label class="pr-inbox-drafts"><input v-model="includeDrafts" type="checkbox" data-ui="pr-inbox.filter-drafts">{{ copy.includeDrafts }}</label>
          <div class="pr-inbox-filter-actions">
            <GcButton data-ui="pr-inbox.filter-apply" @click="applyFilter">{{ copy.applyFilter }}</GcButton>
            <GcButton data-ui="pr-inbox.filter-clear" @click="clearFilter">{{ copy.clearFilter }}</GcButton>
          </div>
          <label class="pr-inbox-field">{{ copy.filterName }}<input v-model="filterName" data-ui="pr-inbox.filter-name" :maxlength="PR_INBOX_FILTER_NAME_MAX_LENGTH"></label>
          <div class="pr-inbox-filter-actions">
            <GcButton data-ui="pr-inbox.filter-save" :disabled="filterName.trim().length === 0 || pendingSaveCount > 0" @click="saveFilter">{{ copy.saveFilter }}</GcButton>
            <GcButton v-if="savedFilterId !== null" data-ui="pr-inbox.filter-delete" @click="store.deleteFilter(savedFilterId)">{{ copy.deleteFilter }}</GcButton>
          </div>
        </form>
      </div>
    </div>

    <template v-if="localSelected">
      <GcEmptyState v-if="repository.repoPath === null" icon="pullRequests" :line="LOCAL_PULL_REQUEST_COPY.noRepository">
        <GcButton disabled :title="LOCAL_PULL_REQUEST_COPY.noRepository">{{ LOCAL_PULL_REQUEST_COPY.create }}</GcButton>
      </GcEmptyState>
      <GcEmptyState v-else-if="localPullRequests.loaded && localPullRequests.records.length === 0" icon="pullRequests" :line="LOCAL_PULL_REQUEST_COPY.empty">
        <GcButton :disabled="repository.localBranches.length < LOCAL_PULL_REQUEST_MIN_BRANCHES" :title="repository.localBranches.length < LOCAL_PULL_REQUEST_MIN_BRANCHES ? LOCAL_PULL_REQUEST_COPY.noBranches : undefined" @click="emit('create-local')">{{ LOCAL_PULL_REQUEST_COPY.create }}</GcButton>
      </GcEmptyState>
      <div v-else class="relative flex-1 overflow-y-auto" data-ui="pr-inbox.local-scroll">
        <ul><li v-for="record in localPullRequests.records" :key="record.id" :style="{ height: `${PR_INBOX_ROW_HEIGHT_PX}px` }">
          <GcPullRequestRow :local="record" @open="openLocal(record.id, record.title)" />
        </li></ul>
      </div>
    </template>
    <template v-else>
    <GcEmptyState v-if="accounts.length === 0 && !accountsLoading && providerCredentialUnavailable" data-ui="pr-inbox.credential-store-unavailable" icon="warning" :line="CREDENTIAL_STORE_COPY.unavailable" :detail="CREDENTIAL_STORE_COPY.detail">
      <GcButton @click="retryCredentialStore(() => providerStore.loadAccounts())">{{ CREDENTIAL_STORE_COPY.retry }}</GcButton>
    </GcEmptyState>
    <GcEmptyState v-else-if="accounts.length === 0 && !accountsLoading" data-ui="provider.no-accounts" icon="pullRequests" :line="copy.noAccounts" />
    <template v-else-if="accounts.length > 0">

    <p v-for="status in teamStatuses.filter(entry => entry.teamMembership?.kind === 'current' || entry.teamMembership?.kind === 'refreshed')" :key="`${status.connectionId}:${status.bucket}`" role="status" class="pr-inbox-note" data-ui="pr-inbox.team-membership"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ teamLine(status) }}</p>

    <div v-if="activeFilterChips.length > 0" class="pr-inbox-active-filters" data-ui="pr-inbox.active-filters" :aria-label="copy.filters">
      <button
        v-for="chip in activeFilterChips"
        :key="chip.id"
        type="button"
        class="pr-inbox-filter-chip"
        data-ui="pr-inbox.filter-chip"
        :aria-label="copy.removeFilter(chip.label)"
        @click="removeFilter(chip.id)"
      >
        <span>{{ chip.label }}</span><span aria-hidden="true">×</span>
      </button>
      <span v-if="hiddenCount !== null && hiddenCount > 0" role="status" data-ui="pr-inbox.hidden-count" class="pr-inbox-hidden-count">{{ copy.hiddenByFilter(hiddenCount) }}</span>
    </div>

    <div v-if="rows.length === 0 && loading" />
    <GcEmptyState v-else-if="rows.length === 0 && errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE" data-ui="pr-inbox.credential-store-unavailable" icon="warning" :line="CREDENTIAL_STORE_COPY.unavailable" :detail="CREDENTIAL_STORE_COPY.detail">
      <GcButton @click="retryCredentialStore(() => store.load())">{{ CREDENTIAL_STORE_COPY.retry }}</GcButton>
    </GcEmptyState>
    <div v-else-if="rows.length === 0 && displayedError !== null" class="pr-inbox-load-error" data-ui="pr-inbox.load-error">
      <GcButton data-ui="pr-inbox.retry" variant="secondary" @click="store.load()">{{ copy.refresh }}</GcButton>
    </div>
    <div v-else-if="rows.length === 0 && hasUnavailableResults" data-ui="pr-inbox.unavailable" />
    <GcEmptyState v-else-if="rows.length === 0" icon="pullRequests" :line="copy.empty" :detail="copy.emptyDetail" />
    <div v-else ref="containerRef" data-ui="pr-inbox.scroll" class="relative flex-1 overflow-y-auto" @scroll="onScroll">
      <ul class="relative" :style="{ height: `${totalHeightPx}px` }">
        <li
          v-for="(row, index) in visibleItems"
          :key="`${row.connectionId}:${row.pullRequest.id}`"
          class="absolute inset-x-0"
          :style="{ top: `${(range.first + index) * PR_INBOX_ROW_HEIGHT_PX}px`, height: `${PR_INBOX_ROW_HEIGHT_PX}px` }"
        >
          <GcPullRequestRow :provider="row" :updated-label="row.pullRequest.providerUpdatedAt === null ? undefined : updatedLabel(row.pullRequest.providerUpdatedAt)" @open="store.openRow(row)" />
        </li>
      </ul>
    </div>
    </template>
    </template>
  </section>
</template>

<style scoped>
.pr-inbox { display: flex; flex-direction: column; gap: var(--gc-island-gap); min-height: 0; flex: 1; }
.pr-inbox-toolbar { position: relative; display: flex; align-items: center; gap: var(--gc-size-8); min-width: 0; }
.pr-inbox-title { flex: none; font-size: var(--gc-size-13); font-weight: 650; }
.pr-inbox-tabs { display: flex; gap: var(--gc-size-4); }
.pr-inbox-tab { display: flex; align-items: center; gap: var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); padding: var(--gc-size-5) var(--gc-size-10); font-size: var(--gc-size-12); white-space: nowrap; }
.pr-inbox-saved { display: flex; align-items: center; gap: var(--gc-size-6); min-width: 0; margin-left: auto; color: var(--gc-tx3); font-size: var(--gc-size-11_5); }
.pr-inbox-saved select { max-width: var(--gc-size-150); }
.pr-inbox-saved select { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); background: var(--gc-panel); color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); }
.pr-inbox-filters [data-ui='pr-inbox.filters-toggle'] { gap: var(--gc-size-4); white-space: nowrap; }
.pr-inbox-filter-count { margin-left: var(--gc-size-5); color: var(--gc-ac); }
.pr-inbox-filter-panel { position: absolute; z-index: 10; right: 0; top: calc(100% + var(--gc-size-6)); display: grid; grid-template-columns: repeat(2, minmax(var(--gc-size-150), 1fr)); gap: var(--gc-size-10); width: min(var(--gc-size-392), calc(100vw - var(--gc-size-72))); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-island-background); box-shadow: var(--gc-island-shadow); padding: var(--gc-size-12); }
.pr-inbox-field { display: grid; gap: var(--gc-size-6); font-size: var(--gc-size-12); min-width: var(--gc-size-150); }
.pr-inbox-field input, .pr-inbox-field select { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); background: var(--gc-panel); color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); min-width: 0; }
.pr-inbox-drafts, .pr-inbox-filter-actions { display: flex; align-items: center; gap: var(--gc-size-8); font-size: var(--gc-size-12); }
.pr-inbox-filter-actions { justify-content: flex-end; }
.pr-inbox-active-filters { display: flex; align-items: center; flex-wrap: wrap; gap: var(--gc-size-6); }
.pr-inbox-filter-chip { display: inline-flex; align-items: center; gap: var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-14); padding: 0 var(--gc-size-8); background: var(--gc-elev); color: var(--gc-tx2); font-size: var(--gc-size-10_5); }
.pr-inbox-filter-chip:hover { background: var(--gc-panel); color: var(--gc-tx); }
.pr-inbox-hidden-count { color: var(--gc-tx2); font-size: var(--gc-size-11_5); }
.pr-inbox-load-error { display: flex; align-items: center; gap: var(--gc-size-8); }
.pr-inbox-note { color: var(--gc-tx2); font-size: var(--gc-size-12); overflow-wrap: anywhere; }
@media (max-width: 760px) {
  .pr-inbox-toolbar { flex-wrap: wrap; }
  .pr-inbox-saved { order: 3; width: 100%; margin-left: 0; }
  .pr-inbox-saved select { flex: 1; max-width: none; }
  .pr-inbox-filter-panel { left: 0; right: auto; grid-template-columns: 1fr; }
  .pr-inbox-row-meta span:nth-child(2) { display: none; }
}
</style>
