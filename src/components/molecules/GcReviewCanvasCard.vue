<script setup lang="ts">
import { computed } from 'vue'

import GcReviewKindBadge from '@/components/atoms/GcReviewKindBadge.vue'
import GcReviewPriorityBadge from '@/components/atoms/GcReviewPriorityBadge.vue'
import { REVIEW_ANALYSIS_COPY as copy } from '@/constants/reviewAnalysis'
import type { ReviewSection } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{ section: ReviewSection; path: string; active?: boolean; current?: boolean }>(), {
  active: false,
  current: false,
})
const emit = defineEmits<{ activate: [section: ReviewSection] }>()

const label = computed(() => copy.nodeCardLabel(props.path, props.section.title, props.section.explanation))
const anchors = computed(() => copy.sectionAnchors(props.section.changedLineRanges.length))
</script>

<template>
  <button
    type="button"
    class="review-canvas-card"
    :class="{ active, current }"
    :data-review-canvas-card="section.id"
    :aria-label="label"
    :aria-current="current ? 'step' : undefined"
    @click="emit('activate', section)"
  >
    <span class="review-canvas-badges">
      <GcReviewPriorityBadge :priority="section.reviewPriority" />
      <GcReviewKindBadge :kind="section.changeKind" />
    </span>
    <span class="review-canvas-title">{{ section.explanation }}</span>
    <span class="review-canvas-footer">
      <span class="review-canvas-section">{{ section.title }}</span>
      <span class="review-canvas-anchors">{{ anchors }}</span>
    </span>
  </button>
</template>

<style scoped>
.review-canvas-card {
  display: grid;
  gap: var(--gc-size-8);
  align-content: start;
  width: 100%;
  height: 100%;
  border: var(--gc-size-1) solid var(--gc-review-node-border);
  border-radius: var(--gc-review-node-radius);
  background: var(--gc-review-node-bg);
  box-shadow: var(--gc-review-node-shadow);
  padding: var(--gc-size-16) var(--gc-size-18);
  text-align: left;
  transition: border-color var(--gc-review-motion) ease, background var(--gc-review-motion) ease;
}
.review-canvas-card:hover { border-color: var(--gc-ac); }
.review-canvas-card:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.review-canvas-card.active { background: var(--gc-review-node-bg-active); border-color: var(--gc-ac); }
.review-canvas-card.current { box-shadow: 0 0 0 var(--gc-size-2) var(--gc-review-anchor-ring); }
.review-canvas-badges { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-4); }
.review-canvas-title {
  display: -webkit-box;
  -webkit-line-clamp: 3;
  -webkit-box-orient: vertical;
  overflow: hidden;
  color: var(--gc-tx);
  font-size: var(--gc-size-12_5);
  line-height: var(--gc-line-body);
}
.review-canvas-footer { display: flex; align-items: baseline; justify-content: space-between; gap: var(--gc-size-8); }
.review-canvas-section {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--gc-tx2);
  font-size: var(--gc-size-11);
  font-weight: 600;
}
.review-canvas-anchors { flex: none; color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
</style>
