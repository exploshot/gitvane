<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import {
  REVIEW_ANALYSIS_COPY as copy,
  REVIEW_CONSTELLATION_COPY,
} from '@/constants/reviewAnalysis'
import { REVIEW_CANVAS_CARD_COPY } from '@/constants/reviewCanvas'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'

const props = withDefaults(defineProps<{ group: ReviewFoldGroup; previewTitle?: string | null }>(), { previewTitle: null })

const emit = defineEmits<{ unfold: [group: ReviewFoldGroup] }>()

const label = computed(() => REVIEW_CANVAS_CARD_COPY.unfold(props.group.sectionCount))
const summary = computed(() => copy.foldCardSummary(props.group.sectionCount, props.group.changedLineCount))
</script>

<template>
  <GcButton unstyled
    type="button"
    class="review-fold-card"
    :data-review-fold="group.id"
    :aria-label="label"
    @click="emit('unfold', group)"
  >
    <strong class="review-fold-count">{{ REVIEW_CANVAS_CARD_COPY.folded(group.sectionCount) }}</strong>
    <span class="review-fold-summary">{{ summary }}</span>
    <span v-if="previewTitle" class="review-fold-preview">{{ REVIEW_CONSTELLATION_COPY.foldPreview(previewTitle) }}</span>
    <span class="review-fold-unfold" aria-hidden="true">
      <GcIcon name="chevron" size="tiny" />
    </span>
  </GcButton>
</template>

<style scoped>
.review-fold-card {
  display: flex;
  align-items: center;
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
.review-fold-count { flex: none; color: var(--gc-tx); font-size: var(--gc-size-11); font-weight: 500; }
.review-fold-summary { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--gc-tx2); font-size: var(--gc-size-10_5); line-height: var(--gc-line-body); }
.review-fold-preview {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--gc-tx2);
  font-size: var(--gc-size-10_5);
}
.review-fold-unfold { display: flex; margin-left: auto; justify-content: center; color: var(--gc-tx2); }
</style>
