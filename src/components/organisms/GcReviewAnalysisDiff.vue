<script setup lang="ts">
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSkeleton from '@/components/atoms/GcSkeleton.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { DIFF_COPY } from '@/constants/diff'
import { REVIEW_ANALYSIS_COPY, REVIEW_ANALYSIS_ICONS, REVIEW_SKELETON_LINES } from '@/constants/reviewAnalysis'
import type { DiffFile, ReviewAnchor } from '@/types/generated/bindings'

defineProps<{ diff: DiffFile | null; anchor: ReviewAnchor | null; loading: boolean; error: string | null }>()
</script>

<template>
  <section class="review-analysis-diff" :aria-label="REVIEW_ANALYSIS_COPY.exactDiffLabel">
    <div v-if="loading" class="review-analysis-diff-busy" role="status" :aria-label="REVIEW_ANALYSIS_COPY.loading">
      <p>{{ REVIEW_ANALYSIS_COPY.loading }}</p>
      <GcSkeleton :lines="REVIEW_SKELETON_LINES.diff" mono />
    </div>
    <p v-else-if="error" class="review-analysis-diff-error" role="alert">{{ error }}</p>
    <GcEmptyState
      v-else-if="diff === null"
      :icon="REVIEW_ANALYSIS_ICONS.diffPlaceholder"
      :line="REVIEW_ANALYSIS_COPY.exactDiffUnavailable"
      :detail="REVIEW_ANALYSIS_COPY.exactDiffPlaceholder"
    />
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
.review-analysis-diff-busy { display: grid; gap: var(--gc-size-10); padding: var(--gc-size-8); }
.review-analysis-diff-busy p { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.review-analysis-diff-error {
  border-left: var(--gc-size-2) solid var(--gc-red);
  background: var(--gc-elev);
  padding: var(--gc-size-10) var(--gc-size-12);
  color: var(--gc-red);
  font-size: var(--gc-size-11);
  line-height: var(--gc-line-body);
}
</style>
