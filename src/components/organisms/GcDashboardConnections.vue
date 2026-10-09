<script setup lang="ts">
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { isPrInboxChangedEvent, PR_INBOX_CHANGED_EVENT } from '@/api/pullRequestInbox'
import { relativeShort } from '@/composables/useRelativeTime'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { DASHBOARD_PR_BUCKETS, DASHBOARD_PR_COPY as copy } from '@/constants/dashboardPullRequests'
import { DASHBOARD_POLISH_COPY } from '@/constants/dashboardPolish'
import { PR_REVIEW_DECISION_COPY, PR_REVIEW_DECISION_TONE } from '@/constants/pullRequestDashboard'
import { useDashboardPullRequestsStore } from '@/stores/dashboardPullRequests'
import { useProvidersStore } from '@/stores/providers'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useShellStore } from '@/stores/shell'
import type { PrInboxBucket, PrInboxPage } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{ bucket?: PrInboxBucket | null }>(), { bucket: null })
const emit = defineEmits<{ 'update:bucket': [bucket: PrInboxBucket | null] }>()
const providers = useProvidersStore()
const store = useDashboardPullRequestsStore()
const inbox = usePullRequestInboxStore()
const shell = useShellStore()
const { accounts } = storeToRefs(providers)
const { pages, loading, syncing, error, syncError, eventError } = storeToRefs(store)
useBackgroundStatusTask({ kind: 'component-progress', active: () => loading.value,
  subject: () => copy.loading, failure: () => error.value })
useBackgroundStatusTask({ kind: 'component-progress', active: () => syncing.value,
  subject: () => copy.refreshing, failure: () => syncError.value })
const accountKey = computed(() => JSON.stringify(accounts.value.map(account => [account.connectionId, account.login])))
const groups = computed(() => DASHBOARD_PR_BUCKETS.filter(bucket => props.bucket === null || props.bucket === bucket).map(bucket => ({ bucket, page: pages.value[bucket], notice: pageNotice(pages.value[bucket], bucket) })))
const groupsElement = ref<HTMLElement | null>(null)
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

async function openReviews(): Promise<void> {
  if (!inbox.restored) await inbox.restoreLastUsed()
  await inbox.selectDashboardBucket(props.bucket)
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
watch(() => props.bucket, async bucket => {
  if (bucket === null) return
  await nextTick()
  if (props.bucket !== bucket) return
  const heading = groupsElement.value?.querySelector<HTMLElement>('h3')
  heading?.focus({ preventScroll: true })
  if (typeof heading?.scrollIntoView === 'function') heading.scrollIntoView({ block: 'nearest', inline: 'nearest' })
})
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
      <h2 class="flex items-center gap-gc-8 text-gc-14 font-semibold text-tx">
        <GcIcon name="pullRequests" class="text-tx2" />{{ copy.title }}
      </h2>
      <GcButton variant="ghost" size="row" class="dashboard-pr-refresh gap-gc-6" :disabled="loading || syncing" :aria-label="copy.refresh" @click="store.refresh()">
        <GcIcon name="spinner" size="branch" class="dashboard-pr-spinner" :class="{ 'dashboard-pr-spinner-active': loading || syncing }" />
        <span class="dashboard-pr-refresh-label" aria-hidden="true">{{ copy.refresh }}</span>
      </GcButton>
    </div>
    <div class="dashboard-pr-filter px-gc-16 pb-gc-10" role="group" :aria-label="DASHBOARD_POLISH_COPY.pullRequestFilter">
      <button type="button" :aria-pressed="bucket === null" @click="emit('update:bucket', null)">{{ DASHBOARD_POLISH_COPY.allPullRequests }}</button>
      <button type="button" :aria-pressed="bucket === 'reviewRequested'" @click="emit('update:bucket', 'reviewRequested')">{{ DASHBOARD_POLISH_COPY.reviewRequests }}</button>
      <button type="button" :aria-pressed="bucket === 'authored'" @click="emit('update:bucket', 'authored')">{{ DASHBOARD_POLISH_COPY.authoredRequests }}</button>
    </div>
    <div v-if="error || syncError || eventError" class="dashboard-pr-notices">
      <div v-if="error || syncError" role="alert" class="border-t border-bd px-gc-16 py-gc-12 text-gc-12 text-tx2">
        <p>{{ error ? copy.unavailable : copy.refreshFailed }}</p>
        <details class="mt-gc-8"><summary class="cursor-pointer">{{ copy.details }}</summary><p class="mt-gc-8 break-words">{{ error ?? syncError }}</p></details>
      </div>
      <p v-if="eventError" role="status" class="px-gc-16 pb-gc-12 text-gc-12 text-tx2">{{ eventError }}</p>
    </div>
    <div ref="groupsElement" class="dashboard-pr-groups" :class="{ 'dashboard-pr-groups-filtered': bucket !== null }">
      <section v-for="group in groups" :key="group.bucket" class="dashboard-pr-group" :data-pr-bucket="group.bucket">
        <h3 tabindex="-1" class="dashboard-pr-heading px-gc-16 py-gc-12 text-gc-12 font-semibold text-tx focus-visible:outline focus-visible:-outline-offset-2 focus-visible:outline-ac">{{ copy.heading[group.bucket] }}</h3>
        <div class="dashboard-pr-list px-gc-16 pb-gc-12 focus-visible:outline focus-visible:outline-ac" role="region" :aria-label="copy.heading[group.bucket]" tabindex="0">
          <ul v-if="group.page && group.page.items.length">
            <li v-for="row in group.page.items" :key="JSON.stringify([row.connectionId, row.repositoryRemoteId, row.pullRequest.number])" class="dashboard-pr-item">
              <button type="button" class="dashboard-pr-row group w-full rounded-gc-6 px-gc-8 py-gc-8 text-left hover:bg-elev focus-visible:bg-elev focus-visible:outline focus-visible:outline-ac" :title="row.pullRequest.title" @click="inbox.openRow(row)">
                <span class="flex items-start gap-gc-8">
                  <span class="dashboard-pr-title min-w-0 flex-1 text-gc-13 font-semibold text-tx">{{ row.pullRequest.title }}</span>
                  <GcIcon name="chevronRight" size="branch" class="mt-gc-4 text-tx2 opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100" />
                </span>
                <span class="dashboard-pr-meta mt-gc-4 flex min-w-0 flex-wrap items-center gap-x-gc-8 gap-y-gc-2 text-gc-12 text-tx2">
                  <span class="min-w-0 break-words" :title="row.repositoryFullPath">{{ row.repositoryFullPath }}</span>
                  <span class="shrink-0 font-semibold">#{{ row.pullRequest.number }}</span>
                  <span :class="accounts.length > 1 ? 'min-w-0 break-words' : 'sr-only'" :title="copy.account(accountLabel(row.connectionId))">{{ copy.account(accountLabel(row.connectionId)) }}</span>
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
    <div class="dashboard-pr-footer px-gc-16 py-gc-12">
      <button type="button" class="text-gc-12 font-semibold text-ac focus-visible:outline focus-visible:outline-ac" @click="openReviews">{{ copy.viewAll }}</button>
    </div>
  </GcCard>
</template>

<style scoped>
.dashboard-pr-card {
  --gc-island-border: var(--gc-bd2);
  --dashboard-pr-motion: 140ms;
  --dashboard-pr-spin-duration: 900ms;
  --dashboard-pr-scroll-cue-size: var(--gc-size-8);
  --dashboard-pr-notice-share: 25%;
  --dashboard-pr-fallback-min-height: 24rem;
  --dashboard-pr-fallback-height: 80dvh;
  --dashboard-pr-fallback-max-height: 40rem;
  display: flex; flex: 1; flex-direction: column; min-height: var(--dashboard-pr-fallback-min-height); overflow: hidden;
}
.dashboard-pr-toolbar, .dashboard-pr-heading, .dashboard-pr-footer, .dashboard-pr-filter { flex-shrink: 0; }
.dashboard-pr-notices { flex-shrink: 0; max-height: var(--dashboard-pr-notice-share); overflow: auto; overscroll-behavior: contain; }
.dashboard-pr-groups { display: grid; flex: 1; grid-template-rows: repeat(2, minmax(0, 1fr)); min-height: 0; }
.dashboard-pr-groups-filtered { grid-template-rows: minmax(0, 1fr); }
.dashboard-pr-group, .dashboard-pr-footer { border-top: var(--gc-size-1) solid var(--gc-bd2); }
.dashboard-pr-group { display: flex; flex-direction: column; min-height: 0; overflow: hidden; }
.dashboard-pr-list {
  flex: 1; min-height: 0; overflow: auto; overscroll-behavior: contain; scrollbar-gutter: stable;
  background:
    linear-gradient(var(--gc-panel), transparent) center top / 100% var(--gc-size-24) local,
    linear-gradient(transparent, var(--gc-panel)) center bottom / 100% var(--gc-size-24) local,
    radial-gradient(farthest-side at center top, var(--gc-bd2), transparent) center top / 100% var(--dashboard-pr-scroll-cue-size) scroll,
    radial-gradient(farthest-side at center bottom, var(--gc-bd2), transparent) center bottom / 100% var(--dashboard-pr-scroll-cue-size) scroll;
  background-repeat: no-repeat;
}
.dashboard-pr-item + .dashboard-pr-item { border-top: var(--gc-size-1) solid var(--gc-bd2); }
.dashboard-pr-title { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow: hidden; }
.dashboard-pr-row { cursor: pointer; transition: background-color var(--dashboard-pr-motion), color var(--dashboard-pr-motion); }
.dashboard-pr-row :deep(svg) { transition: opacity var(--dashboard-pr-motion); }
.dashboard-pr-refresh { transition: background-color var(--dashboard-pr-motion), color var(--dashboard-pr-motion); }
.dashboard-pr-refresh:hover:not(:disabled), .dashboard-pr-refresh:focus-visible { background: var(--gc-elev); color: var(--gc-tx); }
.dashboard-pr-refresh-label { display: grid; }
.dashboard-pr-refresh-label > span { grid-area: 1 / 1; }
.dashboard-pr-spinner { opacity: 0; }
.dashboard-pr-spinner-active { opacity: 1; animation: dashboard-pr-spin var(--dashboard-pr-spin-duration) linear infinite; }
.dashboard-pr-filter { display: flex; flex-wrap: wrap; gap: var(--gc-size-4); }
.dashboard-pr-filter button { padding: var(--gc-size-4) var(--gc-size-8); border-radius: var(--gc-size-6); color: var(--gc-tx2); font-size: var(--gc-size-11); transition: background-color var(--dashboard-pr-motion), color var(--dashboard-pr-motion); }
.dashboard-pr-filter button[aria-pressed="true"] { background: var(--gc-elev2); color: var(--gc-tx); font-weight: 600; }
.dashboard-pr-filter button:hover { background: var(--gc-elev); color: var(--gc-tx); }
.dashboard-pr-filter button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
@keyframes dashboard-pr-spin { to { transform: rotate(1turn); } }
@media (prefers-reduced-motion: reduce) {
  .dashboard-pr-row, .dashboard-pr-row :deep(svg), .dashboard-pr-refresh, .dashboard-pr-filter button { transition: none; }
  .dashboard-pr-spinner-active { animation: none; }
}
@media (width < 1024px), (height < 720px) {
  .dashboard-pr-card {
    flex: none;
    width: 100%;
    height: clamp(var(--dashboard-pr-fallback-min-height), var(--dashboard-pr-fallback-height), var(--dashboard-pr-fallback-max-height));
  }
}
</style>
