<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { usePullRequestInboxAutoRefresh } from '@/composables/usePullRequestInboxAutoRefresh'
import { onTablistKeydown } from '@/composables/useTablistKeyboard'
import { relativeShort } from '@/composables/useRelativeTime'
import { PR_REVIEW_DECISION_COPY, PR_REVIEW_DECISION_TONE } from '@/constants/pullRequestDashboard'
import {
  PR_INBOX_BUCKET_COPY,
  PR_INBOX_BUCKETS,
  PR_INBOX_COPY as copy,
  PR_INBOX_CI_RAW_VALUES,
  PR_INBOX_DIFF_BUCKET_LINES,
  PR_INBOX_FILTER_NAME_MAX_LENGTH,
  PR_INBOX_FILTER_TEXT_MAX_LENGTH,
  PR_INBOX_MAX_DIFF_BUCKET,
  PR_INBOX_OVERSCAN_ROWS,
  PR_INBOX_ROW_HEIGHT_PX,
  PR_INBOX_STALE_REASON_COPY,
  providerFailureCopy,
} from '@/constants/pullRequestInbox'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import { useProvidersStore } from '@/stores/providers'
import { prInboxFilterFromFields, usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import type { InboxRankingSignal, PrInboxAccountStatus, PrInboxRow } from '@/types/generated/bindings'

const store = usePullRequestInboxStore()
const {
  bucket, rows, counts, loading, syncing, error, syncError, accountStatuses, reconnectAccounts, neverSyncedAccounts, failedAccounts,
  accountTruncated, page, filter, filterFields, savedFilterId, savedFilters, rejectedFilterCount, pendingSaveCount,
  rankingError, countError, hiddenCount,
} = storeToRefs(store)
const { accounts } = storeToRefs(useProvidersStore())

usePullRequestInboxAutoRefresh()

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

const editable = computed(() => filterFields.value !== null)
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
const teamStatuses = computed(() => accountStatuses.value.filter((status) =>
  status.bucket === bucket.value && status.teamMembership !== null && status.teamMembership !== undefined))
const gitLabAccounts = computed(() => accounts.value.filter((account) => account.kind === 'gitLab'))

function accountLabel(connectionId: string): string | undefined {
  return accounts.value.find((account) => account.connectionId === connectionId)?.login
}

function failureLine(status: PrInboxAccountStatus): string {
  if (status.state.kind !== 'failed') return ''
  const reason = status.state.reason
  return copy.failed(typeof reason === 'string'
    ? PR_INBOX_STALE_REASON_COPY[reason]
    : providerFailureCopy(reason.provider))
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

function ranking(row: PrInboxRow) {
  return store.rankingForRow(row)
}

function signalValue(row: PrInboxRow, signal: InboxRankingSignal): number | null {
  const component = ranking(row)?.scoreBreakdown.find((entry) => entry.signal === signal)
  return component?.value.kind === 'available' ? component.value.rawValue : null
}

function checksLabel(row: PrInboxRow): string {
  const value = signalValue(row, 'ciUrgency')
  if (value === PR_INBOX_CI_RAW_VALUES.pending) return copy.checksPending
  if (value === PR_INBOX_CI_RAW_VALUES.failed) return copy.checksFailed
  if (value === PR_INBOX_CI_RAW_VALUES.clear) return copy.checksClearOrUnknown
  return copy.checksUnavailable
}

function checksTone(row: PrInboxRow): 'neutral' | 'running' | 'failed' {
  const value = signalValue(row, 'ciUrgency')
  if (value === PR_INBOX_CI_RAW_VALUES.pending) return 'running'
  if (value === PR_INBOX_CI_RAW_VALUES.failed) return 'failed'
  return 'neutral'
}

function changeSizeLabel(row: PrInboxRow): string {
  const bucket = signalValue(row, 'diffSizeBucket')
  if (bucket === null || !Number.isSafeInteger(bucket) || bucket < 0 || bucket > PR_INBOX_MAX_DIFF_BUCKET) {
    return copy.changeSizeUnavailable
  }
  if (bucket === 0) return copy.noChangedLines
  if (bucket === PR_INBOX_MAX_DIFF_BUCKET) {
    return copy.changedLineMinimum((PR_INBOX_MAX_DIFF_BUCKET - 1) * PR_INBOX_DIFF_BUCKET_LINES + 1)
  }
  return copy.changedLineRange((bucket - 1) * PR_INBOX_DIFF_BUCKET_LINES + 1, bucket * PR_INBOX_DIFF_BUCKET_LINES)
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
          v-for="entry in PR_INBOX_BUCKETS"
          :key="entry"
          type="button"
          role="tab"
          data-ui="pr-inbox.bucket"
          :data-bucket="entry"
          :aria-selected="entry === bucket"
          :tabindex="entry === bucket ? 0 : -1"
          class="pr-inbox-tab focus-visible:outline focus-visible:outline-ac"
          :class="entry === bucket ? 'bg-acbg' : ''"
          @click="store.selectBucket(entry)"
        >
          {{ PR_INBOX_BUCKET_COPY[entry] }}
          <span v-if="counts[entry] !== null" data-ui="pr-inbox.count" class="text-tx3">{{ counts[entry] }}</span>
        </button>
      </div>
      <label class="pr-inbox-saved"><span>{{ copy.savedFilters }}</span>
        <select data-ui="pr-inbox.saved-filters" :value="savedFilterId ?? ''" @change="selectSaved">
          <option value="">{{ copy.noSavedFilter }}</option>
          <option v-for="saved in savedFilters" :key="saved.id" :value="saved.id">{{ saved.name }}</option>
        </select>
      </label>
      <details class="pr-inbox-filters">
        <summary>{{ copy.filters }}<span v-if="activeFilterCount > 0" class="pr-inbox-filter-count">{{ activeFilterCount }}</span></summary>
        <form class="pr-inbox-filter-panel" data-ui="pr-inbox.filter" @submit.prevent="applyFilter">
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
      </details>
      <GcButton data-ui="pr-inbox.refresh" :disabled="syncing" @click="store.sweep()">{{ syncing ? copy.syncing : copy.refresh }}</GcButton>
    </div>

    <p v-if="!editable" role="status" class="pr-inbox-note">{{ copy.unsupportedFilter }}</p>
    <p v-if="rejectedFilterCount > 0" role="status" class="pr-inbox-note">{{ copy.rejectedFilters(rejectedFilterCount) }}</p>
    <p v-if="error !== null" role="alert" class="pr-inbox-note text-red" data-ui="pr-inbox.error">{{ error }}</p>
    <p v-if="countError !== null" role="status" class="pr-inbox-note" data-ui="pr-inbox.count-error">{{ copy.hiddenCountUnavailable }}</p>
    <p v-if="syncError !== null" role="alert" class="pr-inbox-note text-red" data-ui="pr-inbox.sync-error">{{ copy.syncFailed(syncError) }}</p>
    <p v-if="rankingError !== null" role="status" class="pr-inbox-note" data-ui="pr-inbox.ranking-error">{{ REVIEW_ANALYSIS_COPY.rankingUnavailable }}</p>
    <ul v-if="reconnectAccounts.length > 0" class="pr-inbox-note" data-ui="pr-inbox.reconnect">
      <li v-for="status in reconnectAccounts" :key="status.connectionId" data-ui="pr-inbox.reconnect-row"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ copy.reconnect }}</li>
    </ul>
    <ul v-if="neverSyncedAccounts.length > 0" class="pr-inbox-note" data-ui="pr-inbox.never-synced">
      <li v-for="status in neverSyncedAccounts" :key="status.connectionId" data-ui="pr-inbox.never-synced-row"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ copy.neverSynced }}</li>
    </ul>
    <p v-for="status in failedAccounts" :key="status.connectionId" role="alert" class="pr-inbox-note" data-ui="pr-inbox.failed"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ failureLine(status) }}</p>
    <p v-for="status in teamStatuses" :key="`${status.connectionId}:${status.bucket}`" role="status" class="pr-inbox-note" data-ui="pr-inbox.team-membership"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ teamLine(status) }}</p>
    <p v-for="account in gitLabAccounts" :key="account.connectionId" role="status" class="pr-inbox-note" data-ui="pr-inbox.gitlab-verdict">{{ account.login }}: {{ copy.gitLabVerdictUnavailable }}</p>
    <p v-if="accountTruncated" role="status" class="pr-inbox-note">{{ copy.accountTruncated }}</p>
    <p v-if="page?.truncated" role="status" class="pr-inbox-note" data-ui="pr-inbox.truncated">{{ copy.truncated }}</p>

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

    <GcEmptyState v-if="rows.length === 0 && loading" icon="spinner" :line="copy.loading" />
    <GcEmptyState v-else-if="rows.length === 0 && hasUnavailableResults" icon="failed" :line="copy.unavailable" :detail="copy.unavailableDetail" data-ui="pr-inbox.unavailable" />
    <GcEmptyState v-else-if="rows.length === 0" icon="pullRequests" :line="copy.empty" :detail="copy.emptyDetail" />
    <div v-else ref="containerRef" data-ui="pr-inbox.scroll" class="relative flex-1 overflow-y-auto" @scroll="onScroll">
      <ul class="relative" :style="{ height: `${totalHeightPx}px` }">
        <li
          v-for="(row, index) in visibleItems"
          :key="`${row.connectionId}:${row.pullRequest.id}`"
          class="absolute inset-x-0"
          :style="{ top: `${(range.first + index) * PR_INBOX_ROW_HEIGHT_PX}px`, height: `${PR_INBOX_ROW_HEIGHT_PX}px` }"
        >
          <button
            type="button"
            data-ui="pr-inbox.row"
            class="pr-inbox-row focus-visible:outline focus-visible:outline-ac"
            @click="store.openRow(row)"
          >
            <span class="pr-inbox-number">#{{ row.pullRequest.number }}</span>
            <span class="pr-inbox-row-copy">
              <span class="pr-inbox-row-title" :title="row.pullRequest.title">{{ row.pullRequest.title }}</span>
              <span class="pr-inbox-row-meta">
                <span data-ui="pr-inbox.repository">{{ row.repositoryFullPath }}</span>
                <span>{{ row.pullRequest.author ?? copy.unknownAuthor }}</span>
                <span v-if="row.pullRequest.providerUpdatedAt !== null" data-ui="pr-inbox.updated">{{ updatedLabel(row.pullRequest.providerUpdatedAt) }}</span>
              </span>
            </span>
            <span class="pr-inbox-row-statuses">
              <GcStatusPill class="shrink-0" :tone="checksTone(row)" :label="checksLabel(row)" data-ui="pr-inbox.checks" />
              <GcStatusPill
                class="shrink-0"
                :tone="row.pullRequest.reviewDecision === null ? 'neutral' : PR_REVIEW_DECISION_TONE[row.pullRequest.reviewDecision]"
                :label="row.pullRequest.reviewDecision === null ? copy.noReviewDecision : PR_REVIEW_DECISION_COPY[row.pullRequest.reviewDecision]"
                data-ui="pr-inbox.review-state"
              />
              <GcStatusPill
                class="shrink-0"
                :tone="row.isDraft ? 'draft' : 'neutral'"
                :label="row.isDraft ? copy.draft : copy.readyForReview"
                data-ui="pr-inbox.draft-state"
              />
              <GcStatusPill class="shrink-0" tone="neutral" :label="changeSizeLabel(row)" data-ui="pr-inbox.change-size" />
            </span>
          </button>
        </li>
      </ul>
    </div>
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
.pr-inbox-saved select, .pr-inbox-filters summary { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); background: var(--gc-panel); color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); }
.pr-inbox-filters summary { cursor: pointer; list-style-position: inside; font-size: var(--gc-size-12); white-space: nowrap; }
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
.pr-inbox-row { display: flex; align-items: center; gap: var(--gc-size-10); width: 100%; height: 100%; border-bottom: var(--gc-size-1) solid var(--gc-bd); padding: var(--gc-size-7) var(--gc-size-14); text-align: left; }
.pr-inbox-row:hover { background: var(--gc-elev); }
.pr-inbox-number { width: var(--gc-size-44); flex: none; color: var(--gc-tx3); font-family: var(--gc-font-mono); font-size: var(--gc-size-11_5); }
.pr-inbox-row-copy { display: grid; min-width: 0; flex: 1; gap: var(--gc-size-3); }
.pr-inbox-row-title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-12); font-weight: 550; }
.pr-inbox-row-meta { display: flex; min-width: 0; gap: var(--gc-size-10); overflow: hidden; color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
.pr-inbox-row-meta span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.pr-inbox-row-statuses { display: flex; align-items: center; flex-wrap: wrap; gap: var(--gc-size-5); min-width: 0; }
.pr-inbox-note { color: var(--gc-tx2); font-size: var(--gc-size-12); overflow-wrap: anywhere; }
@media (max-width: 760px) {
  .pr-inbox-toolbar { flex-wrap: wrap; }
  .pr-inbox-saved { order: 3; width: 100%; margin-left: 0; }
  .pr-inbox-saved select { flex: 1; max-width: none; }
  .pr-inbox-filter-panel { left: 0; right: auto; grid-template-columns: 1fr; }
  .pr-inbox-row-meta span:nth-child(2) { display: none; }
}
</style>
