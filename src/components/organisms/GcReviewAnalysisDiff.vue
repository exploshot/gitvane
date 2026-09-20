<script setup lang="ts">
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { DIFF_COPY } from '@/constants/diff'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import type { DiffFile, ReviewAnchor } from '@/types/generated/bindings'

defineProps<{ diff: DiffFile | null; anchor: ReviewAnchor | null; loading: boolean; error: string | null }>()
</script>

<template>
  <section class="review-analysis-diff" aria-label="Exact review diff">
    <p v-if="loading" role="status">{{ REVIEW_ANALYSIS_COPY.loading }}</p>
    <p v-else-if="error" role="alert">{{ error }}</p>
    <p v-else-if="diff === null" role="status">{{ REVIEW_ANALYSIS_COPY.exactDiffUnavailable }}</p>
    <template v-else>
      <GcDiffFileHeader :file="diff" />
      <p v-if="diff.binary">{{ DIFF_COPY.binary }}</p>
      <p v-else-if="diff.hunks.length === 0">{{ DIFF_COPY.noHunks }}</p>
      <GcVirtualDiff v-else :hunks="diff.hunks" :selected-anchor="anchor" :context-key="diff.context?.id ?? ''" bounded />
    </template>
  </section>
</template>

<style scoped>
.review-analysis-diff { display: flex; min-width: 0; flex: 1; flex-direction: column; gap: var(--gc-size-8); overflow: hidden; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); }
</style>
