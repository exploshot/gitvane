<script setup lang="ts">
import { isCredentialBusy, isCredentialPending } from '@/utils/transientErrors'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcPrQueryClauseBuilder from '@/components/molecules/GcPrQueryClauseBuilder.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import { storeToRefs } from 'pinia'
import { computed, inject, onMounted, onScopeDispose, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import GcPullRequestRow from '@/components/molecules/GcPullRequestRow.vue'
import { prInboxClauseChipLabel } from '@/composables/prInboxFilterChips'
import type { SavedPrViewDraftClause } from '@/composables/savedPrViewFilter'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useCredentialStoreFocusRetry } from '@/composables/useCredentialStoreFocusRetry'
import { useCredentialApprovalTask } from '@/composables/useCredentialApprovalTask'
import { useCredentialBusyRetry } from '@/composables/useCredentialBusyRetry'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { useIssueHoverScopesStore } from '@/stores/issueHoverScopes'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { relativeShort } from '@/composables/useRelativeTime'
import { LOCAL_PULL_REQUEST_COPY, LOCAL_PULL_REQUEST_MIN_BRANCHES } from '@/constants/localPullRequests'
import { MULTIPLAN_COPY, MULTIPLAN_TAB } from '@/constants/multiplan'
import {
  PR_INBOX_BUCKET_COPY,
  PR_INBOX_CLAUSE_FIELDS,
  PR_INBOX_BUCKETS,
  PR_INBOX_BUSY_FOLLOW_UP,
  PR_INBOX_CREDENTIAL_TASK_IDENTITY,
  PR_INBOX_COPY as copy,
  PR_INBOX_EMPTY_STATES,
  PR_INBOX_FILTER_NAME_MAX_LENGTH,
  PR_INBOX_OVERSCAN_ROWS,
  PR_INBOX_ROW_HEIGHT_PX,
  type PrInboxEmptyKind,
} from '@/constants/pullRequestInbox'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useProvidersStore } from '@/stores/providers'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useRepositoryStore } from '@/stores/repository'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { EMPTY_PR_INBOX_FILTER, prInboxFilterFromDraft, savedViewAccountId, usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import type { PrInboxAccountStatus } from '@/types/generated/bindings'

const store = usePullRequestInboxStore()
const props = withDefaults(defineProps<{ multiplanSelected?: boolean }>(), { multiplanSelected: false })
const emit = defineEmits<{ 'create-local': []; 'select-multiplan': [selected: boolean] }>()
const localPullRequests = useLocalPullRequestsStore()
const repository = useRepositoryStore()
const shell = useShellStore()
const workspace = useWorkspaceStore()
const localSelected = ref(false)
const filtersOpen = ref(false)
const filterTrigger = ref<InstanceType<typeof GcButton> | null>(null)
const {
  bucket, rows, counts, loading, error, accountStatuses, neverSyncedAccounts, failedAccounts,
  accountTruncated, filter, filterDraft, repositoryOptions, repositoryDirectory, savedFilterId, savedFilters,
  pendingSaveCount, hiddenCount,
} = storeToRefs(store)
const providerStore = useProvidersStore()
const savedViews = useSavedPrViewsStore()
const { accounts, accountsLoading } = storeToRefs(providerStore)
const providerCredentialUnavailable = computed(() => providerStore.accountStates.some(state => state.kind === 'credentialPending'))
const inboxCredentialPending = computed(() => accountStatuses.value.some(status => status.state.kind === 'credentialPending'))
const providerCredentialBusy = computed(() => providerStore.accountStates.some(state => state.kind === 'credentialBusy'))
const credentialStoreBusy = computed(() => rows.value.length === 0 && !providerCredentialUnavailable.value
  && !isCredentialPending(store.errorCode)
  && (providerCredentialBusy.value || isCredentialBusy(store.errorCode) || isCredentialBusy(providerStore.accountLoadCode)))
const credentialStoreWaiting = computed(() => !credentialStoreBusy.value && (
  (accounts.value.length === 0 && providerCredentialUnavailable.value)
  || (rows.value.length === 0 && inboxCredentialPending.value)
  || isCredentialPending(store.errorCode)
))
useCredentialBusyRetry(() => credentialStoreBusy.value && !accountsLoading.value, () => store.retryLoad(), PR_INBOX_CREDENTIAL_TASK_IDENTITY)
const backgroundTasks = useBackgroundTasksStore()
const credentialBusyJobExists = computed(() => backgroundTasks.queued.some(task => task.kind === 'credential-busy' && task.identityKey === PR_INBOX_CREDENTIAL_TASK_IDENTITY))
useCredentialApprovalTask(() => credentialStoreWaiting.value && !accountsLoading.value && !providerCredentialUnavailable.value
  && !isCredentialPending(providerStore.accountLoadCode), () => null,
  () => PR_INBOX_CREDENTIAL_TASK_IDENTITY)
useCredentialStoreFocusRetry(() => credentialStoreWaiting.value && !accountsLoading.value, () => store.retryLoad())
const selectedTab = computed(() => props.multiplanSelected ? MULTIPLAN_TAB : localSelected.value ? 'local' : bucket.value ?? 'all')
const allCount = computed(() => {
  if (bucket.value === null) return rows.value.length
  const identities = PR_INBOX_BUCKETS.flatMap(entry => store.pages[entry]?.items ?? [])
    .map(row => JSON.stringify([row.providerAccountId, row.repositoryRemoteId, row.pullRequest.remotePullRequestId]))
  return new Set(identities).size
})
const tabs = computed(() => ([
  { id: 'all', label: copy.allBuckets, count: allCount.value, countDataUi: 'pr-inbox.count', attributes: { 'data-ui': 'pr-inbox.bucket', 'data-bucket': 'all' } },
  ...PR_INBOX_BUCKETS.map(entry => ({ id: entry, label: PR_INBOX_BUCKET_COPY[entry], count: counts.value[entry], countDataUi: 'pr-inbox.count', attributes: { 'data-ui': 'pr-inbox.bucket', 'data-bucket': entry } })),
  { id: 'local', label: copy.localScope, count: localPullRequests.records.length, countDataUi: 'pr-inbox.count', attributes: { 'data-ui': 'pr-inbox.bucket', 'data-bucket': 'local' } },
  { id: MULTIPLAN_TAB, label: MULTIPLAN_COPY.title, attributes: { 'data-ui': 'pr-inbox.multiplan' } },
] as const))
function selectTab(value: string): void {
  emit('select-multiplan', value === MULTIPLAN_TAB)
  if (value === MULTIPLAN_TAB) return
  if (value === 'local') { localSelected.value = true; return }
  selectProvider(value === 'all' ? null : value as typeof bucket.value)
}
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
useBackgroundStatusTask({ kind: 'component-progress', active: () => loading.value || store.initialLoadPending,
  subject: () => copy.loading })

const draftOperator = ref<'and' | 'or'>('and')
const draftClauses = ref<SavedPrViewDraftClause[]>([])
const includeDrafts = ref(true)
const filterName = ref('')

watch(filter, () => {
  draftOperator.value = filterDraft.value?.operator ?? 'and'
  draftClauses.value = filterDraft.value?.clauses ?? []
  includeDrafts.value = filter.value.includeDrafts
}, { immediate: true })

let initialized = false
let reloadAfterInitialization = false
watch([() => accounts.value.map(account => account.connectionId).join(),
  () => providerStore.accountRestorationRevision], ([, revision], [, previousRevision]) => {
  if (initialized) void store.load()
  else if (revision !== previousRevision) reloadAfterInitialization = true
})

onMounted(async () => {
  await store.initialize()
  initialized = true
  if (reloadAfterInitialization) void store.load()
})

const inboxRows = computed(() => rows.value)
const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(
  inboxRows, PR_INBOX_ROW_HEIGHT_PX, PR_INBOX_OVERSCAN_ROWS,
)
const issueHover = inject(ISSUE_HOVER_CONTEXT, null)
const issueScopes = useIssueHoverScopesStore()
const issueTracker = useIssueTrackerStore()
const issueRepositoryPaths = computed(() => [...new Set(workspace.tabs.flatMap(tab =>
  tab.kind === 'repository' && tab.available && tab.repoPath !== null ? [tab.repoPath] : []))])
const issueLocalPath = computed(() => repository.repoPath !== null && issueRepositoryPaths.value.includes(repository.repoPath)
  ? repository.repoPath : null)
const issueScopeIdentity = computed(() => JSON.stringify([workspace.activeTabId, issueRepositoryPaths.value,
  repository.repoPath, repository.loadGeneration, issueTracker.revision,
  accounts.value.map(account => [account.connectionId, account.providerAccountId]), providerStore.accountRestorationRevision]))
watch([visibleItems, localSelected, issueScopeIdentity], () => {
  if (issueHover === null) return
  void issueScopes.ensure(localSelected.value ? [] : visibleItems.value,
    localSelected.value ? issueLocalPath.value : null, issueRepositoryPaths.value, issueScopeIdentity.value, 'pullRequests')
}, { immediate: true, flush: 'sync' })
onScopeDispose(() => issueScopes.clear())

type FilterChipTarget = number | 'drafts' | 'unsupported'

const activeFilterChips = computed(() => {
  const draft = filterDraft.value
  if (draft === null) return [{ id: 'unsupported' as FilterChipTarget, label: copy.unsupportedFilterChip }]
  const chips: { id: FilterChipTarget; label: string }[] = draft.clauses.map((clause, index) => (
    { id: index, label: prInboxClauseChipLabel(clause, repositoryDirectory.value) }))
  if (!filter.value.includeDrafts) chips.push({ id: 'drafts', label: copy.draftsExcludedFilterChip })
  return chips
})
const canSaveAsView = computed(() => filterName.value.trim().length > 0 && filter.value.query !== null
  && savedViewAccountId() !== null && !savedViews.mutationPending)
const activeFilterCount = computed(() => activeFilterChips.value.length)
const hasUnavailableResults = computed(() =>
  failedAccounts.value.length > 0 || neverSyncedAccounts.value.length > 0 || accountTruncated.value)
const inboxEmptyKind = computed<PrInboxEmptyKind | null>(() => {
  if (rows.value.length > 0) return null
  if (credentialStoreBusy.value) return 'credentialBusy'
  if (credentialStoreWaiting.value) return 'credentialPending'
  if (loading.value || store.initialLoadPending || error.value !== null || hasUnavailableResults.value) return null
  return 'noPullRequests'
})
const inboxEmptyState = computed(() => {
  if (inboxEmptyKind.value === null) return null
  const state = PR_INBOX_EMPTY_STATES[inboxEmptyKind.value]
  return inboxEmptyKind.value === 'credentialBusy' && credentialBusyJobExists.value
    ? { ...state, detail: `${state.detail} ${PR_INBOX_BUSY_FOLLOW_UP}` }
    : state
})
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

function removeFilter(target: FilterChipTarget): void {
  const draft = filterDraft.value
  if (target === 'unsupported' || draft === null) {
    clearFilter()
    return
  }
  const clauses = typeof target === 'number' ? draft.clauses.filter((_, index) => index !== target) : draft.clauses
  const keepDrafts = target === 'drafts' ? true : filter.value.includeDrafts
  void store.applyFilter(prInboxFilterFromDraft({ operator: draft.operator, clauses }, keepDrafts))
}

function applyFilter(): void {
  void store.applyFilter(prInboxFilterFromDraft({ operator: draftOperator.value, clauses: draftClauses.value }, includeDrafts.value))
}

function clearFilter(): void {
  void store.applyFilter({ ...EMPTY_PR_INBOX_FILTER })
}

function selectSaved(id: string): void {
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

async function saveFilterAsView(): Promise<void> {
  const name = filterName.value
  if (await store.saveFilterAsSavedView(name) && filterName.value === name) filterName.value = ''
}
</script>

<template>
  <section class="pr-inbox" data-ui="pr-inbox">
    <GcToolbar class="pr-inbox-toolbar" :label="copy.tabs" density="compact">
      <template #start>
      <GcSectionHeader variant="panel" as="span" :title="copy.tabs" aria-hidden="true" class="flex-none" />
      <GcTabs class="pr-inbox-tabs" :label="copy.tabs" :tabs="tabs" :model-value="selectedTab" size="compact"
        @update:model-value="selectTab" />
      </template>
      <template #end>
      <GcFormField v-if="!multiplanSelected && !localSelected && accounts.length > 0" class="pr-inbox-saved" :label="copy.savedFilters">
        <GcSelect data-ui="pr-inbox.saved-filters" surface="raised" :model-value="savedFilterId ?? ''" @update:model-value="selectSaved">
          <option value="">{{ copy.noSavedFilter }}</option>
          <option v-for="saved in savedFilters" :key="saved.id" :value="saved.id">{{ saved.name }}</option>
        </GcSelect>
      </GcFormField>
      <div v-if="!multiplanSelected && !localSelected && accounts.length > 0" class="pr-inbox-filters">
        <GcButton ref="filterTrigger" data-ui="pr-inbox.filters-toggle" size="row" aria-haspopup="dialog" :aria-expanded="filtersOpen" @click="filtersOpen = !filtersOpen"><GcIcon name="filter" size="control" />{{ copy.filters }}<GcCountBadge v-if="activeFilterCount > 0" :count="activeFilterCount" tone="accent" class="ml-gc-5" /></GcButton>
        <GcPopover :open="filtersOpen" inline :anchor="filterTrigger?.getElement()" :label="copy.filters" placement="belowEnd" class="pr-inbox-filter-panel" data-ui="pr-inbox.filter" @close="filtersOpen = false">
          <form @submit.prevent="applyFilter">
          <GcPrQueryClauseBuilder
            v-model:operator="draftOperator"
            v-model:clauses="draftClauses"
            namespace="pr-inbox.filter"
            :fields="PR_INBOX_CLAUSE_FIELDS"
            :repositories="repositoryOptions"
          />
          <GcFormField class="pr-inbox-drafts" :label="copy.includeDrafts" inline><GcTextInput v-model:checked="includeDrafts" type="checkbox" data-ui="pr-inbox.filter-drafts" /></GcFormField>
          <div class="pr-inbox-filter-actions">
            <GcButton data-ui="pr-inbox.filter-apply" @click="applyFilter">{{ copy.applyFilter }}</GcButton>
            <GcButton data-ui="pr-inbox.filter-clear" @click="clearFilter">{{ copy.clearFilter }}</GcButton>
          </div>
          <GcFormField class="pr-inbox-field" :label="copy.filterName"><GcTextInput v-model="filterName" surface="raised" data-ui="pr-inbox.filter-name" :maxlength="PR_INBOX_FILTER_NAME_MAX_LENGTH" /></GcFormField>
          <div class="pr-inbox-filter-actions">
            <GcButton data-ui="pr-inbox.filter-save" :disabled="filterName.trim().length === 0 || pendingSaveCount > 0" @click="saveFilter">{{ copy.saveFilter }}</GcButton>
            <GcButton data-ui="pr-inbox.filter-save-view" :disabled="!canSaveAsView" @click="saveFilterAsView">{{ copy.saveFilterAsView }}</GcButton>
            <GcButton v-if="savedFilterId !== null" data-ui="pr-inbox.filter-delete" @click="store.deleteFilter(savedFilterId)">{{ copy.deleteFilter }}</GcButton>
          </div>
          </form>
        </GcPopover>
      </div>
      </template>
    </GcToolbar>

    <GcSurface variant="island" class="pr-inbox-card">
    <slot v-if="multiplanSelected" name="multiplan" />
    <template v-else-if="localSelected">
      <GcEmptyState v-if="repository.repoPath === null" icon="pullRequests" :line="LOCAL_PULL_REQUEST_COPY.noRepository">
        <GcButton disabled :title="LOCAL_PULL_REQUEST_COPY.noRepository">{{ LOCAL_PULL_REQUEST_COPY.create }}</GcButton>
      </GcEmptyState>
      <GcEmptyState v-else-if="localPullRequests.loaded && localPullRequests.records.length === 0" icon="pullRequests" :line="LOCAL_PULL_REQUEST_COPY.empty">
        <GcButton :disabled="repository.localBranches.length < LOCAL_PULL_REQUEST_MIN_BRANCHES" :title="repository.localBranches.length < LOCAL_PULL_REQUEST_MIN_BRANCHES ? LOCAL_PULL_REQUEST_COPY.noBranches : undefined" @click="emit('create-local')">{{ LOCAL_PULL_REQUEST_COPY.create }}</GcButton>
      </GcEmptyState>
      <div v-else class="relative flex-1 overflow-y-auto" data-ui="pr-inbox.local-scroll" data-issue-prefetch-root>
        <ul><li v-for="record in localPullRequests.records" :key="record.id" :style="{ height: `${PR_INBOX_ROW_HEIGHT_PX}px` }">
          <GcPullRequestRow :local="record" :issue-scope="issueScopes.local(repository.repoPath)" @open="openLocal(record.id, record.title)" />
        </li></ul>
      </div>
    </template>
    <template v-else>
    <GcEmptyState v-if="rows.length === 0 && accounts.length === 0 && providerStore.unavailable.length === 0 && providerStore.accountsLoaded && !store.initialLoadPending && !credentialStoreWaiting" data-ui="provider.no-accounts" icon="pullRequests" :line="copy.noAccounts" />
    <template v-else-if="accounts.length > 0 || providerStore.unavailable.length > 0 || rows.length > 0 || credentialStoreWaiting">

    <p v-for="status in teamStatuses.filter(entry => entry.teamMembership?.kind === 'current' || entry.teamMembership?.kind === 'refreshed')" :key="`${status.connectionId}:${status.bucket}`" role="status" class="pr-inbox-note" data-ui="pr-inbox.team-membership"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ teamLine(status) }}</p>

    <div v-if="activeFilterChips.length > 0" class="pr-inbox-active-filters" data-ui="pr-inbox.active-filters" :aria-label="copy.filters">
      <GcButton unstyled
        v-for="chip in activeFilterChips"
        :key="chip.id"
        type="button"
        data-ui="pr-inbox.filter-chip"
        :aria-label="copy.removeFilter(chip.label)"
        @click="removeFilter(chip.id)"
      >
        <GcStatusPill tone="neutral" :label="`${chip.label} ×`" />
      </GcButton>
      <span v-if="hiddenCount !== null && hiddenCount > 0" role="status" data-ui="pr-inbox.hidden-count" class="pr-inbox-hidden-count">{{ copy.hiddenByFilter(hiddenCount) }}</span>
    </div>

    <GcEmptyState v-if="inboxEmptyState !== null" :data-ui="inboxEmptyState.dataUi" layout="stage" :icon="inboxEmptyState.icon" :line="inboxEmptyState.line" :detail="inboxEmptyState.detail" />
    <div v-else-if="rows.length === 0 && (loading || store.initialLoadPending)" />
    <div v-else-if="rows.length === 0 && error !== null" />
    <div v-else-if="rows.length === 0 && hasUnavailableResults" data-ui="pr-inbox.unavailable" />
    <div v-else ref="containerRef" data-ui="pr-inbox.scroll" data-issue-prefetch-root class="relative flex-1 overflow-y-auto" @scroll="onScroll">
      <ul class="relative" :style="{ height: `${totalHeightPx}px` }">
        <li
          v-for="(row, index) in visibleItems"
          :key="`${row.connectionId}:${row.pullRequest.id}`"
          class="absolute inset-x-0"
          :style="{ top: `${(range.first + index) * PR_INBOX_ROW_HEIGHT_PX}px`, height: `${PR_INBOX_ROW_HEIGHT_PX}px` }"
        >
          <GcPullRequestRow :provider="row" :issue-scope="issueScopes.provider(row)" :updated-label="row.pullRequest.providerUpdatedAt === null ? undefined : updatedLabel(row.pullRequest.providerUpdatedAt)" @open="store.openRow(row)" />
        </li>
      </ul>
    </div>
    </template>
    </template>
    </GcSurface>
  </section>
</template>

<style scoped>
.pr-inbox { display: flex; flex-direction: column; gap: var(--gc-island-gap); min-height: 0; flex: 1; }
.pr-inbox-card { display: flex; flex-direction: column; min-height: 0; flex: 1; overflow: hidden; }
.pr-inbox-toolbar { position: relative; }
.pr-inbox-saved { display: flex; align-items: center; gap: var(--gc-size-6); min-width: 0; margin-left: auto; color: var(--gc-tx3); font-size: var(--gc-size-11_5); }
.pr-inbox-saved [role="combobox"] { max-width: var(--gc-size-150); }
.pr-inbox-saved [role="combobox"] { color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); }
.pr-inbox-filters [data-ui='pr-inbox.filters-toggle'] { gap: var(--gc-size-4); white-space: nowrap; }
.pr-inbox-filter-panel form { display: flex; flex-direction: column; gap: var(--gc-size-10); width: min(var(--gc-size-392), calc(100vw - var(--gc-size-72))); padding: var(--gc-size-12); }
.pr-inbox-field { display: grid; gap: var(--gc-size-6); font-size: var(--gc-size-12); min-width: var(--gc-size-150); }
.pr-inbox-field input { color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); min-width: 0; }
.pr-inbox-drafts, .pr-inbox-filter-actions { display: flex; align-items: center; gap: var(--gc-size-8); font-size: var(--gc-size-12); }
.pr-inbox-filter-actions { justify-content: flex-end; }
.pr-inbox-active-filters { display: flex; align-items: center; flex-wrap: wrap; gap: var(--gc-size-6); }
.pr-inbox-hidden-count { color: var(--gc-tx2); font-size: var(--gc-size-11_5); }
.pr-inbox-note { color: var(--gc-tx2); font-size: var(--gc-size-12); overflow-wrap: anywhere; }
@media (max-width: 760px) {
  .pr-inbox-toolbar { flex-wrap: wrap; }
  .pr-inbox-saved { order: 3; width: 100%; margin-left: 0; }
  .pr-inbox-saved [role="combobox"] { flex: 1; max-width: none; }
  .pr-inbox-row-meta span:nth-child(2) { display: none; }
}
</style>
