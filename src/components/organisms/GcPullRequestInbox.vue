<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { usePullRequestInboxAutoRefresh } from '@/composables/usePullRequestInboxAutoRefresh'
import { relativeShort } from '@/composables/useRelativeTime'
import { PR_REVIEW_DECISION_COPY, PR_REVIEW_DECISION_TONE } from '@/constants/pullRequestDashboard'
import {
  PR_INBOX_BUCKET_COPY,
  PR_INBOX_BUCKETS,
  PR_INBOX_COPY as copy,
  PR_INBOX_FILTER_NAME_MAX_LENGTH,
  PR_INBOX_FILTER_TEXT_MAX_LENGTH,
  PR_INBOX_OVERSCAN_ROWS,
  PR_INBOX_ROW_HEIGHT_PX,
  PR_INBOX_STALE_REASON_COPY,
  providerFailureCopy,
} from '@/constants/pullRequestInbox'
import { useProvidersStore } from '@/stores/providers'
import { prInboxFilterFromFields, usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import type { PrInboxAccountStatus } from '@/types/generated/bindings'

const store = usePullRequestInboxStore()
const {
  bucket, rows, counts, loading, syncing, error, syncError, reconnectAccounts, neverSyncedAccounts, failedAccounts,
  accountTruncated, page, filter, filterFields, savedFilterId, savedFilters, rejectedFilterCount,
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
const hasUnavailableResults = computed(() =>
  failedAccounts.value.length > 0 || neverSyncedAccounts.value.length > 0 || accountTruncated.value)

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

function updatedLabel(updatedAt: number): string {
  return relativeShort(updatedAt, Date.now())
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
  await store.saveFilter(filterName.value)
  if (store.error === null) filterName.value = ''
}
</script>

<template>
  <section class="pr-inbox" data-ui="pr-inbox">
    <div class="flex flex-wrap items-center gap-gc-8">
      <div role="tablist" :aria-label="copy.tabs" class="flex gap-gc-6">
        <button
          v-for="entry in PR_INBOX_BUCKETS"
          :key="entry"
          type="button"
          role="tab"
          data-ui="pr-inbox.bucket"
          :data-bucket="entry"
          :aria-selected="entry === bucket"
          class="rounded-gc-20 border border-bd px-gc-10 py-gc-5 text-gc-12 focus-visible:outline focus-visible:outline-ac"
          :class="entry === bucket ? 'bg-acbg' : ''"
          @click="store.selectBucket(entry)"
        >
          {{ PR_INBOX_BUCKET_COPY[entry] }}
          <span v-if="counts[entry] !== null" data-ui="pr-inbox.count" class="text-tx3">{{ counts[entry] }}</span>
        </button>
      </div>
      <GcButton class="ml-auto" data-ui="pr-inbox.refresh" :disabled="syncing" @click="store.sweep()">{{ syncing ? copy.syncing : copy.refresh }}</GcButton>
    </div>

    <form class="flex flex-wrap items-end gap-gc-8" data-ui="pr-inbox.filter" @submit.prevent="applyFilter">
      <label class="pr-inbox-field">{{ copy.filterTitle }}<input v-model="titleText" data-ui="pr-inbox.filter-title" :maxlength="PR_INBOX_FILTER_TEXT_MAX_LENGTH" spellcheck="false"></label>
      <label class="pr-inbox-field">{{ copy.filterRepository }}<input v-model="repositoryText" data-ui="pr-inbox.filter-repository" :maxlength="PR_INBOX_FILTER_TEXT_MAX_LENGTH" spellcheck="false"></label>
      <label class="flex items-center gap-gc-6 text-gc-12"><input v-model="includeDrafts" type="checkbox" data-ui="pr-inbox.filter-drafts">{{ copy.includeDrafts }}</label>
      <GcButton data-ui="pr-inbox.filter-apply" @click="applyFilter">{{ copy.applyFilter }}</GcButton>
      <GcButton data-ui="pr-inbox.filter-clear" @click="clearFilter">{{ copy.clearFilter }}</GcButton>
      <label class="pr-inbox-field">{{ copy.savedFilters }}
        <select data-ui="pr-inbox.saved-filters" :value="savedFilterId ?? ''" @change="selectSaved">
          <option value="">{{ copy.noSavedFilter }}</option>
          <option v-for="saved in savedFilters" :key="saved.id" :value="saved.id">{{ saved.name }}</option>
        </select>
      </label>
      <GcButton v-if="savedFilterId !== null" data-ui="pr-inbox.filter-delete" @click="store.deleteFilter(savedFilterId)">{{ copy.deleteFilter }}</GcButton>
      <label class="pr-inbox-field">{{ copy.filterName }}<input v-model="filterName" data-ui="pr-inbox.filter-name" :maxlength="PR_INBOX_FILTER_NAME_MAX_LENGTH"></label>
      <GcButton data-ui="pr-inbox.filter-save" :disabled="filterName.trim().length === 0" @click="saveFilter">{{ copy.saveFilter }}</GcButton>
    </form>

    <p v-if="!editable" role="status" class="pr-inbox-note">{{ copy.unsupportedFilter }}</p>
    <p v-if="rejectedFilterCount > 0" role="status" class="pr-inbox-note">{{ copy.rejectedFilters(rejectedFilterCount) }}</p>
    <p v-if="error !== null" role="alert" class="pr-inbox-note text-red" data-ui="pr-inbox.error">{{ error }}</p>
    <p v-if="syncError !== null" role="alert" class="pr-inbox-note text-red" data-ui="pr-inbox.sync-error">{{ copy.syncFailed(syncError) }}</p>
    <ul v-if="reconnectAccounts.length > 0" class="pr-inbox-note" data-ui="pr-inbox.reconnect">
      <li v-for="status in reconnectAccounts" :key="status.connectionId" data-ui="pr-inbox.reconnect-row"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ copy.reconnect }}</li>
    </ul>
    <ul v-if="neverSyncedAccounts.length > 0" class="pr-inbox-note" data-ui="pr-inbox.never-synced">
      <li v-for="status in neverSyncedAccounts" :key="status.connectionId" data-ui="pr-inbox.never-synced-row"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ copy.neverSynced }}</li>
    </ul>
    <p v-for="status in failedAccounts" :key="`${status.connectionId}:${status.bucket}`" role="alert" class="pr-inbox-note" data-ui="pr-inbox.failed"><span v-if="accountLabel(status.connectionId)">{{ accountLabel(status.connectionId) }}: </span>{{ failureLine(status) }}</p>
    <p v-if="accountTruncated" role="status" class="pr-inbox-note">{{ copy.accountTruncated }}</p>
    <p v-if="page?.truncated" role="status" class="pr-inbox-note" data-ui="pr-inbox.truncated">{{ copy.truncated }}</p>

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
            class="flex h-full w-full items-center gap-gc-10 border-b border-bd px-gc-14 text-left hover:bg-elev focus-visible:outline focus-visible:outline-ac"
            @click="store.openRow(row)"
          >
            <span class="w-gc-56 shrink-0 font-mono text-gc-11_5 text-tx3">#{{ row.pullRequest.number }}</span>
            <GcStatusPill v-if="row.isDraft" class="shrink-0" tone="draft" :label="copy.draft" data-ui="pr-inbox.draft" />
            <span class="min-w-0 flex-1 truncate text-gc-12" :title="row.pullRequest.title">{{ row.pullRequest.title }}</span>
            <span class="shrink-0 truncate text-gc-11_5 text-tx2" data-ui="pr-inbox.repository">{{ row.repositoryFullPath }}</span>
            <span class="shrink-0 text-gc-11_5 text-tx3">{{ row.pullRequest.author ?? copy.unknownAuthor }}</span>
            <span v-if="row.pullRequest.providerUpdatedAt !== null" class="shrink-0 text-gc-11_5 text-tx3" data-ui="pr-inbox.updated">{{ updatedLabel(row.pullRequest.providerUpdatedAt) }}</span>
            <GcStatusPill
              v-if="row.pullRequest.reviewDecision !== null"
              class="shrink-0"
              :tone="PR_REVIEW_DECISION_TONE[row.pullRequest.reviewDecision]"
              :label="PR_REVIEW_DECISION_COPY[row.pullRequest.reviewDecision]"
            />
          </button>
        </li>
      </ul>
    </div>
  </section>
</template>

<style scoped>
.pr-inbox { display: flex; flex-direction: column; gap: var(--gc-island-gap); min-height: 0; flex: 1; }
.pr-inbox-field { display: grid; gap: var(--gc-size-6); font-size: var(--gc-size-12); min-width: var(--gc-size-150); }
.pr-inbox-field input, .pr-inbox-field select { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); background: var(--gc-panel); color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); min-width: 0; }
.pr-inbox-note { color: var(--gc-tx2); font-size: var(--gc-size-12); overflow-wrap: anywhere; }
</style>
