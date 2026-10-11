<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { storeToRefs } from 'pinia'
import { computed } from 'vue'

import { attentionChip, pullRequestChip } from '@/composables/dashboardSummaryChip'
import { useDashboardAttention } from '@/composables/useDashboardAttention'
import { DASHBOARD_SUMMARY_COPY as copy } from '@/constants/dashboardSummary'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useDashboardPullRequestsStore } from '@/stores/dashboardPullRequests'
import { useProvidersStore } from '@/stores/providers'
import type { PrInboxBucket } from '@/types/generated/bindings'

defineProps<{ attentionOnly: boolean; bucket: PrInboxBucket | null }>()
defineEmits<{ repositories: []; attention: []; reviews: [bucket: PrInboxBucket] }>()

const { rows, refreshing } = storeToRefs(useDashboardRepositoriesStore())
const { pages, error, syncError } = storeToRefs(useDashboardPullRequestsStore())
const { accounts } = storeToRefs(useProvidersStore())
const { items, valid, hasStatus } = useDashboardAttention()
const readyCount = computed(() => rows.value.filter(row => row.phase === 'ready' && row.summary !== null).length)
const unavailableCount = computed(() => rows.value.filter(row => row.phase !== 'ready' || row.summary === null).length)
const attentionCount = computed(() => new Set(items.value.map(item => item.repoPath)).size)
const attention = computed(() => attentionChip({
  hasStatus: hasStatus.value, valid: valid.value, refreshing: refreshing.value,
  attentionCount: attentionCount.value, total: rows.value.length, unavailable: unavailableCount.value,
}))

function reviewSummary(bucket: PrInboxBucket) {
  const page = pages.value[bucket]
  if (page === null) return { value: copy.unknown, detail: copy.unknown }
  const coverage = page.accounts.filter(account => account.bucket === null || account.bucket === bucket)
  const incomplete = error.value !== null || syncError.value !== null || coverage.length === 0 || coverage.some(account => account.state.kind !== 'complete'
    || (bucket === 'reviewRequested' && (account.teamMembership?.kind === 'unavailable' || account.teamMembership?.kind === 'refreshFailed')))
  return pullRequestChip({
    loaded: page.items.length,
    available: bucket === 'reviewRequested' ? page.reviewRequestedCount : page.authoredCount,
    truncated: page.truncated,
    incomplete,
  })
}

const reviewRequested = computed(() => reviewSummary('reviewRequested'))
const authored = computed(() => reviewSummary('authored'))
</script>

<template>
  <nav :aria-label="copy.overview" class="dashboard-summary">
    <GcButton unstyled type="button" class="summary-chip" :aria-pressed="!attentionOnly && bucket === null" :disabled="rows.length === 0" :title="copy.checked(readyCount, rows.length)" @click="$emit('repositories')">
      <span class="summary-value">{{ refreshing && readyCount === 0 ? copy.unknown : rows.length }}</span>
      <span class="summary-copy"><span>{{ copy.repositories }}</span><span class="summary-detail">{{ copy.checked(readyCount, rows.length) }}</span></span>
    </GcButton>
    <GcButton unstyled type="button" class="summary-chip" :aria-pressed="attentionOnly" :disabled="attentionCount === 0" :aria-label="copy.accessible(attention.value, copy.attention, attention.detail)" @click="$emit('attention')">
      <span class="summary-value">{{ attention.value }}</span>
      <span class="summary-copy"><span>{{ copy.attention }}</span><span class="summary-detail">{{ attention.detail }}</span></span>
    </GcButton>
    <template v-if="accounts.length > 0">
      <GcButton unstyled type="button" class="summary-chip" :aria-pressed="bucket === 'reviewRequested'" :aria-label="copy.accessible(reviewRequested.value, copy.awaitingReview, reviewRequested.detail)" @click="$emit('reviews', 'reviewRequested')">
        <span class="summary-value">{{ reviewRequested.value }}</span>
        <span class="summary-copy"><span>{{ copy.awaitingReview }}</span><span class="summary-detail">{{ reviewRequested.detail }}</span></span>
      </GcButton>
      <GcButton unstyled type="button" class="summary-chip" :aria-pressed="bucket === 'authored'" :aria-label="copy.accessible(authored.value, copy.authored, authored.detail)" @click="$emit('reviews', 'authored')">
        <span class="summary-value">{{ authored.value }}</span>
        <span class="summary-copy"><span>{{ copy.authored }}</span><span class="summary-detail">{{ authored.detail }}</span></span>
      </GcButton>
    </template>
  </nav>
</template>

<style scoped>
.dashboard-summary { --summary-motion: 140ms; display: flex; flex-wrap: wrap; gap: var(--gc-size-8); min-width: 0; }
.summary-chip { display: flex; align-items: center; gap: var(--gc-size-10); min-width: 0; border: var(--gc-size-1) solid transparent; border-radius: var(--gc-size-8); padding: var(--gc-size-8) var(--gc-size-12); color: var(--gc-tx2); text-align: left; transition: color var(--summary-motion), background var(--summary-motion), border-color var(--summary-motion); }
.summary-chip:hover:not(:disabled) { color: var(--gc-tx); background: var(--gc-elev); }
.summary-chip[aria-pressed="true"] { color: var(--gc-ac2); background: var(--gc-acbg); border-color: var(--gc-bd2); }
.summary-chip:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.summary-chip:disabled { cursor: default; }
.summary-value { font-size: var(--gc-size-18); font-weight: 600; font-variant-numeric: tabular-nums; }
.summary-copy { display: flex; flex-direction: column; gap: var(--gc-size-2); font-size: var(--gc-size-12); white-space: nowrap; }
.summary-detail { color: var(--gc-tx2); font-size: var(--gc-size-11); }
@media (prefers-reduced-motion: reduce) { .summary-chip { transition: none; } }
</style>
