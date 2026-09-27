<script setup lang="ts">
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcReviewKindBadge from '@/components/atoms/GcReviewKindBadge.vue'
import GcReviewPriorityBadge from '@/components/atoms/GcReviewPriorityBadge.vue'
import {
  REVIEW_ANALYSIS_COPY as copy,
  REVIEW_CHANGE_KIND_LABELS,
  REVIEW_CONSTELLATION_COPY,
  REVIEW_PRIORITY_LABELS,
} from '@/constants/reviewAnalysis'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'

const props = withDefaults(defineProps<{ group: ReviewFoldGroup; previewTitle?: string | null }>(), { previewTitle: null })

const emit = defineEmits<{ unfold: [group: ReviewFoldGroup] }>()

const label = computed(() => copy.unfoldGroup(
  REVIEW_PRIORITY_LABELS[props.group.reviewPriority],
  REVIEW_CHANGE_KIND_LABELS[props.group.changeKind],
))
const summary = computed(() => copy.foldCardSummary(props.group.sectionCount, props.group.changedLineCount))
</script>

<template>
  <button
    type="button"
    class="review-fold-card"
    :data-review-fold="group.id"
    :aria-label="label"
    @click="emit('unfold', group)"
  >
    <span class="review-fold-badges">
      <GcReviewPriorityBadge :priority="group.reviewPriority" />
      <GcReviewKindBadge :kind="group.changeKind" />
    </span>
    <span class="review-fold-summary">{{ summary }}</span>
    <span v-if="previewTitle" class="review-fold-preview">{{ REVIEW_CONSTELLATION_COPY.foldPreview(previewTitle) }}</span>
    <span class="review-fold-unfold" aria-hidden="true">
      <GcIcon name="chevron" size="tiny" />
    </span>
  </button>
</template>

<style scoped>
.review-fold-card {
  display: grid;
  gap: var(--gc-size-4);
  width: 100%;
  height: 100%;
  overflow: hidden;
  border: var(--gc-size-1) dashed var(--gc-review-node-border);
  border-radius: var(--gc-review-node-radius);
  background: var(--gc-panel);
  padding: var(--gc-size-7) var(--gc-size-10);
  text-align: left;
}
.review-fold-card:hover { border-color: var(--gc-ac); background: var(--gc-acbg); }
.review-fold-card:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-fold-badges { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-4); }
.review-fold-summary { color: var(--gc-tx2); font-size: var(--gc-size-10_5); line-height: var(--gc-line-body); }
.review-fold-preview {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--gc-tx2);
  font-size: var(--gc-size-10_5);
}
.review-fold-unfold { display: flex; justify-content: center; color: var(--gc-tx2); }
</style>
