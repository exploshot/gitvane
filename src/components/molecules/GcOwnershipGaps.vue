<script setup lang="ts">
import type { OwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipFreshness } from '@/composables/useOwnershipGaps'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { REVIEW_ANALYSIS_COPY as copy } from '@/constants/reviewAnalysis'

defineProps<{ result: OwnershipGaps | null; freshness?: OwnershipFreshness; repositoryAvailable: boolean }>()
</script>

<template>
  <section v-if="result?.state === 'available' && repositoryAvailable" class="review-analysis-owners" :aria-label="copy.ownersTitle">
    <GcSectionHeader variant="eyebrow" as="h3" :title="copy.ownersTitle" />
    <p v-if="freshness?.kind === 'degraded'" class="review-analysis-owners-not-live" role="status">{{ copy.ownersNotLive(copy.ownersWatchReason[freshness.reason]) }}</p>
    <GcEmptyState v-if="result.files.length === 0" icon="check" :line="copy.ownersNoGaps" />
    <ul v-else>
      <li v-for="directory in result.directories" :key="directory.path">
        {{ directory.path }} · {{ copy.ownersDirectoryFiles(directory.uncoveredHotspotFiles) }}
      </li>
      <li v-for="file in result.files" :key="file.path">
        {{ file.path }} · {{ copy.ownersFileDetail(file.commitCount) }}
      </li>
    </ul>
  </section>
  <p v-else-if="result?.state === 'absent' && repositoryAvailable" class="review-analysis-inline-hint" role="status">{{ copy.ownersAbsent }}</p>
  <p v-else-if="result?.state === 'unavailable' && repositoryAvailable" class="review-analysis-owners-unavailable review-analysis-inline-hint" role="status">{{ copy.ownersUnavailable }}</p>
</template>

<style scoped>
.review-analysis-owners { padding: var(--gc-size-10) var(--gc-size-12); }
.review-analysis-inline-hint { margin: 0; padding: var(--gc-size-10) var(--gc-size-12); color: var(--gc-tx3); font-size: var(--gc-size-11); }
</style>
