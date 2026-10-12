<script setup lang="ts">
import type { OwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipFreshness } from '@/composables/useOwnershipGaps'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { REVIEW_ANALYSIS_COPY as copy } from '@/constants/reviewAnalysis'

defineProps<{ result: OwnershipGaps | null; freshness?: OwnershipFreshness; showUnavailable?: boolean }>()
</script>

<template>
  <section v-if="result?.state === 'available'" class="review-analysis-owners" :aria-label="copy.ownersTitle">
    <p class="review-analysis-label">{{ copy.ownersTitle }}</p>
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
  <p v-else-if="showUnavailable && result?.state !== 'available'" class="review-analysis-owners-unavailable" role="status">{{ copy.ownersUnavailable }}</p>
</template>

<style scoped>
.review-analysis-owners-unavailable {
  margin: var(--gc-size-8) var(--gc-size-12);
  padding: var(--gc-size-10) var(--gc-size-12);
  border: var(--gc-size-1) solid var(--gc-bd2);
  border-radius: var(--gc-size-8);
  background: var(--gc-panel);
  color: var(--gc-tx3);
}
</style>
