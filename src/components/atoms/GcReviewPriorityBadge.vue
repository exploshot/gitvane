<script setup lang="ts">
import { REVIEW_PRIORITY_LABELS } from '@/constants/reviewAnalysis'
import type { ReviewPriority } from '@/types/generated/bindings'

defineProps<{ priority: ReviewPriority }>()
</script>

<template>
  <span class="gc-review-priority-badge" :data-review-priority="priority">{{ REVIEW_PRIORITY_LABELS[priority] }}</span>
</template>

<style scoped>
.gc-review-priority-badge {
  display: inline-flex;
  flex: none;
  align-items: center;
  border-radius: var(--gc-size-20);
  padding: var(--gc-size-2) var(--gc-size-7);
  font-size: var(--gc-size-10_5);
  font-weight: 600;
  letter-spacing: var(--gc-track-badge);
  line-height: var(--gc-line-identity);
  text-transform: uppercase;
}
.gc-review-priority-badge[data-review-priority='primary'] { background: var(--gc-review-primary-bg); color: var(--gc-review-primary); }
.gc-review-priority-badge[data-review-priority='secondary'] { background: var(--gc-review-secondary-bg); color: var(--gc-review-secondary); }
.gc-review-priority-badge[data-review-priority='skim'] { background: var(--gc-review-skim-bg); color: var(--gc-review-skim); }
</style>
