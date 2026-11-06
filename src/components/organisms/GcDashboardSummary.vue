<script setup lang="ts">
import GcTabs from '@/components/molecules/GcTabs.vue'
import { storeToRefs } from 'pinia'
import { computed } from 'vue'

import { attentionChip, pullRequestChip } from '@/composables/dashboardSummaryChip'
import { useDashboardAttention } from '@/composables/useDashboardAttention'
import { DASHBOARD_SUMMARY_COPY as copy } from '@/constants/dashboardSummary'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useProvidersStore } from '@/stores/providers'
import type { PrInboxBucket } from '@/types/generated/bindings'

defineProps<{ attentionOnly: boolean; bucket: PrInboxBucket | null }>()
const emit = defineEmits<{ repositories: []; attention: []; reviews: [bucket: PrInboxBucket] }>()

const { rows, refreshing } = storeToRefs(useDashboardRepositoriesStore())
const { dashboardPages: pages, dashboardError: error, dashboardSyncError: syncError } = storeToRefs(usePullRequestInboxStore())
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
    rateLimited: coverage.some(account => account.state.kind === 'failed'
      && typeof account.state.reason === 'object' && 'rateLimited' in account.state.reason),
  })
}

const reviewRequested = computed(() => reviewSummary('reviewRequested'))
const authored = computed(() => reviewSummary('authored'))
const summaryTabs = computed(() => [
  { id: 'repositories', label: copy.repositories, count: refreshing.value && readyCount.value === 0 ? copy.unknown : rows.value.length,
    description: copy.checked(readyCount.value, rows.value.length), disabled: rows.value.length === 0 },
  { id: 'attention', label: copy.attention, count: attention.value.value, description: attention.value.detail,
    ariaLabel: copy.accessible(attention.value.value, copy.attention, attention.value.detail), disabled: attentionCount.value === 0 },
  ...(accounts.value.length > 0 ? [
    { id: 'reviewRequested' as const, label: copy.awaitingReview, count: reviewRequested.value.value, description: reviewRequested.value.detail,
      ariaLabel: copy.accessible(reviewRequested.value.value, copy.awaitingReview, reviewRequested.value.detail) },
    { id: 'authored' as const, label: copy.authored, count: authored.value.value, description: authored.value.detail,
      ariaLabel: copy.accessible(authored.value.value, copy.authored, authored.value.detail) },
  ] : []),
] as const)
function selectSummary(id: 'repositories' | 'attention' | PrInboxBucket): void {
  if (id === 'repositories') emit('repositories')
  else if (id === 'attention') emit('attention')
  else emit('reviews', id)
}
</script>

<template>
  <GcTabs class="dashboard-summary" :label="copy.overview" :tabs="summaryTabs"
    :model-value="attentionOnly ? 'attention' : bucket ?? 'repositories'" @update:model-value="selectSummary" />
</template>

<style scoped>
.dashboard-summary { max-width: 100%; flex-wrap: wrap; }
</style>
