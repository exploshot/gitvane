<script setup lang="ts">
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { computed, onBeforeUnmount, onMounted, watch } from 'vue'
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { isPrInboxChangedEvent, PR_INBOX_CHANGED_EVENT } from '@/api/pullRequestInbox'
import { relativeShort } from '@/composables/useRelativeTime'
import { DASHBOARD_PR_BUCKETS, DASHBOARD_PR_COPY as copy } from '@/constants/dashboardPullRequests'
import { PR_REVIEW_DECISION_COPY, PR_REVIEW_DECISION_TONE } from '@/constants/pullRequestDashboard'
import { useDashboardPullRequestsStore } from '@/stores/dashboardPullRequests'
import { useProvidersStore } from '@/stores/providers'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useShellStore } from '@/stores/shell'
import type { PrInboxBucket, PrInboxPage } from '@/types/generated/bindings'

const providers = useProvidersStore()
const store = useDashboardPullRequestsStore()
const inbox = usePullRequestInboxStore()
const shell = useShellStore()
const { accounts } = storeToRefs(providers)
const { pages, loading, syncing, error, syncError, eventError } = storeToRefs(store)
const accountKey = computed(() => JSON.stringify(accounts.value.map(account => [account.connectionId, account.login])))
const groups = computed(() => DASHBOARD_PR_BUCKETS.map(bucket => ({ bucket, page: pages.value[bucket], notice: pageNotice(pages.value[bucket], bucket) })))
let alive = true
let unlisten: (() => void) | undefined

function pageNotice(page: PrInboxPage | null, bucket: PrInboxBucket): string | null {
  if (page === null) return null
  const statuses = page.accounts.filter(account => account.bucket === null || account.bucket === bucket)
  if (statuses.some(account => account.state.kind === 'reconnectRequired')) return copy.reconnect
  if (statuses.some(account => account.state.kind === 'neverSynced')) return copy.neverSynced
  if (statuses.length === 0 || statuses.some(account => account.state.kind === 'failed' || account.state.kind === 'partial')) return copy.incomplete
  if (page.truncated || statuses.some(account => account.state.kind === 'truncated')) return copy.truncated
  if (bucket === 'reviewRequested' && statuses.some(account => account.teamMembership?.kind === 'unavailable' || account.teamMembership?.kind === 'refreshFailed')) return copy.teamUnavailable
  return null
}

function openReviews(): void {
  shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface })
}

function accountLabel(connectionId: string): string {
  return accounts.value.find(account => account.connectionId === connectionId)?.login ?? connectionId
}

function updatedLabel(timestamp: number | null): string | null {
  if (timestamp === null || !Number.isSafeInteger(timestamp) || timestamp <= 0) return null
  return copy.updated(relativeShort(timestamp, Date.now()))
}

watch(accountKey, key => { void store.initialize(key) }, { immediate: true })
onMounted(() => {
  if (!isTauri()) return
  void listen<unknown>(PR_INBOX_CHANGED_EVENT, event => {
    if (!alive) return
    if (!isPrInboxChangedEvent(event.payload)) { store.eventError = copy.invalidEvent; return }
    store.eventError = null
    void store.load()
  }).then(stop => {
    if (!alive) { stop(); return }
    unlisten = stop
  }).catch(() => {
    if (alive) store.eventError = copy.eventsUnavailable
  })
})
onBeforeUnmount(() => { alive = false; unlisten?.() })
</script>

<template>
  <GcCard data-connection-id="reviews" data-connection-actionable="true" class="dashboard-pr-card">
    <div class="dashboard-pr-toolbar flex items-center justify-between gap-gc-12 px-gc-16 py-gc-12">
      <h2 class="flex items-center gap-gc-8 text-gc-13 font-semibold text-tx">
        <GcIcon name="pullRequests" class="text-tx2" />{{ copy.title }}
      </h2>
      <GcButton variant="ghost" size="row" class="gap-gc-6" :disabled="loading || syncing" @click="store.refresh()">{{ syncing ? copy.refreshing : copy.refresh }}</GcButton>
    </div>
    <div v-if="error || syncError || eventError || (loading && !pages.authored && !pages.reviewRequested)" class="dashboard-pr-notices">
      <div v-if="error || syncError" role="alert" class="border-t border-bd px-gc-16 py-gc-12 text-gc-12 text-tx2">
        <p>{{ error ? copy.unavailable : copy.refreshFailed }}</p>
        <details class="mt-gc-8"><summary class="cursor-pointer">{{ copy.details }}</summary><p class="mt-gc-8 break-words">{{ error ?? syncError }}</p></details>
      </div>
      <p v-if="eventError" role="status" class="px-gc-16 pb-gc-12 text-gc-12 text-tx2">{{ eventError }}</p>
      <p v-if="loading && !pages.authored && !pages.reviewRequested" role="status" class="px-gc-16 pb-gc-12 text-gc-12 text-tx2">{{ copy.loading }}</p>
    </div>
    <div class="dashboard-pr-groups">
      <section v-for="group in groups" :key="group.bucket" class="dashboard-pr-group border-t border-bd" :data-pr-bucket="group.bucket">
        <h3 class="dashboard-pr-heading px-gc-16 py-gc-12 text-gc-12 font-semibold text-tx">{{ copy.heading[group.bucket] }}</h3>
        <div class="dashboard-pr-list px-gc-16 pb-gc-12 focus-visible:outline focus-visible:outline-ac" role="region" :aria-label="copy.heading[group.bucket]" tabindex="0">
          <ul v-if="group.page && group.page.items.length">
            <li v-for="row in group.page.items" :key="JSON.stringify([row.connectionId, row.repositoryRemoteId, row.pullRequest.number])" class="dashboard-pr-item">
              <button type="button" class="dashboard-pr-row group w-full rounded-gc-6 px-gc-8 py-gc-8 text-left hover:bg-elev focus-visible:bg-elev focus-visible:outline focus-visible:outline-ac" :title="row.pullRequest.title" @click="inbox.openRow(row)">
                <span class="flex items-start gap-gc-8">
                  <span class="dashboard-pr-title min-w-0 flex-1 text-gc-13 font-semibold text-tx">{{ row.pullRequest.title }}</span>
                  <GcIcon name="chevronRight" size="branch" class="mt-gc-4 text-tx2 opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100" />
                </span>
                <span class="mt-gc-4 flex min-w-0 items-center gap-gc-8 text-gc-12 text-tx2">
                  <span class="min-w-0 truncate" :title="row.repositoryFullPath">{{ row.repositoryFullPath }}</span>
                  <span class="shrink-0 font-semibold">#{{ row.pullRequest.number }}</span>
                  <span :class="accounts.length > 1 ? 'min-w-0 truncate' : 'sr-only'" :title="copy.account(accountLabel(row.connectionId))">{{ copy.account(accountLabel(row.connectionId)) }}</span>
                  <span v-if="updatedLabel(row.pullRequest.providerUpdatedAt) !== null" class="ml-auto shrink-0">{{ updatedLabel(row.pullRequest.providerUpdatedAt) }}</span>
                </span>
                <span v-if="row.isDraft || row.pullRequest.reviewDecision !== null" class="mt-gc-4 flex flex-wrap items-center gap-x-gc-8 gap-y-gc-4 text-gc-12 text-tx2">
                  <GcStatusPill v-if="row.isDraft" tone="draft" :label="copy.draft" />
                  <GcStatusPill v-if="row.pullRequest.reviewDecision !== null" :tone="PR_REVIEW_DECISION_TONE[row.pullRequest.reviewDecision]" :label="PR_REVIEW_DECISION_COPY[row.pullRequest.reviewDecision]" />
                </span>
              </button>
            </li>
          </ul>
          <p v-else-if="group.page && !group.notice && !error && !syncError" class="text-gc-12 text-tx2">{{ copy.empty[group.bucket] }}</p>
          <p v-if="group.notice" class="mt-gc-8 text-gc-12 text-tx2">{{ group.notice }}</p>
        </div>
      </section>
    </div>
    <div class="dashboard-pr-footer border-t border-bd px-gc-16 py-gc-12">
      <button type="button" class="text-gc-12 font-semibold text-ac focus-visible:outline focus-visible:outline-ac" @click="openReviews">{{ copy.viewAll }}</button>
    </div>
  </GcCard>
</template>

<style scoped>
.dashboard-pr-card {
  --dashboard-pr-notice-share: 25%;
  --dashboard-pr-fallback-min-height: 24rem;
  --dashboard-pr-fallback-height: 80dvh;
  --dashboard-pr-fallback-max-height: 40rem;
  display: flex; flex: 1; flex-direction: column; min-height: 0; overflow: hidden;
}
.dashboard-pr-toolbar, .dashboard-pr-heading, .dashboard-pr-footer { flex-shrink: 0; }
.dashboard-pr-notices { flex-shrink: 0; max-height: var(--dashboard-pr-notice-share); overflow: auto; overscroll-behavior: contain; }
.dashboard-pr-groups { display: grid; flex: 1; grid-template-rows: repeat(2, minmax(0, 1fr)); min-height: 0; }
.dashboard-pr-group { display: flex; flex-direction: column; min-height: 0; overflow: hidden; }
.dashboard-pr-list { flex: 1; min-height: 0; overflow: auto; overscroll-behavior: contain; scrollbar-gutter: stable; }
.dashboard-pr-item + .dashboard-pr-item { border-top: var(--gc-size-1) solid var(--gc-bd); }
.dashboard-pr-title { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow: hidden; }
.dashboard-pr-row { cursor: pointer; }
@media (width < 1024px), (height < 720px) {
  .dashboard-pr-card {
    flex: none;
    width: 100%;
    height: clamp(var(--dashboard-pr-fallback-min-height), var(--dashboard-pr-fallback-height), var(--dashboard-pr-fallback-max-height));
  }
}
</style>
