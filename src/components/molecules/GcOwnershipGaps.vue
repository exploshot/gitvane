<script setup lang="ts">
import type { OwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipFreshness } from '@/composables/useOwnershipGaps'
import { REVIEW_ANALYSIS_COPY as copy } from '@/constants/reviewAnalysis'

defineProps<{ result: OwnershipGaps | null; freshness: OwnershipFreshness }>()
</script>

<template>
  <section v-if="result?.state === 'available'" class="review-analysis-owners" :aria-label="copy.ownersTitle">
    <p class="review-analysis-label">{{ copy.ownersTitle }}</p>
    <p v-if="freshness.kind === 'degraded'" class="review-analysis-owners-not-live" role="status">{{ copy.ownersNotLive(copy.ownersWatchReason[freshness.reason]) }}</p>
    <p v-if="result.files.length === 0">{{ copy.ownersNoGaps }}</p>
    <ul v-else>
      <li v-for="directory in result.directories" :key="directory.path">
        {{ directory.path }} · {{ copy.ownersDirectoryFiles(directory.uncoveredHotspotFiles) }}
      </li>
      <li v-for="file in result.files" :key="file.path">
        {{ file.path }} · {{ copy.ownersFileDetail(file.commitCount) }}
      </li>
    </ul>
  </section>
  <p v-else-if="result?.state === 'unavailable' || result?.state === 'repositoryUnavailable' || result?.state === 'readError'" class="review-analysis-owners-unavailable" role="status">{{ copy.ownersUnavailable }}</p>
</template>
