<script setup lang="ts">
import { computed } from 'vue'

import { REVIEW_CHANGE_KIND_GROUPS, REVIEW_CHANGE_KIND_LABELS } from '@/constants/reviewAnalysis'
import { REVIEW_PRIORITY_LABELS } from '@/constants/reviewAnalysis'
import type { ReviewChangeKind, ReviewPriority } from '@/types/generated/bindings'

const props = defineProps<{
  variant: 'kind' | 'priority'
  value: ReviewChangeKind | ReviewPriority
}>()

const group = computed(() => props.variant === 'kind' ? REVIEW_CHANGE_KIND_GROUPS[props.value as ReviewChangeKind] : undefined)
const label = computed(() => props.variant === 'kind'
  ? REVIEW_CHANGE_KIND_LABELS[props.value as ReviewChangeKind]
  : REVIEW_PRIORITY_LABELS[props.value as ReviewPriority])
</script>

<template>
  <span
    class="gc-review-badge"
    :class="variant === 'kind' ? 'gc-review-kind-badge' : 'gc-review-priority-badge'"
    :data-review-kind="variant === 'kind' ? value : undefined"
    :data-review-kind-group="group"
    :data-review-priority="variant === 'priority' ? value : undefined"
  >{{ label }}</span>
</template>

<style scoped>
.gc-review-badge {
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
.gc-review-kind-badge { border: var(--gc-size-1) solid var(--gc-bd); }
.gc-review-kind-badge[data-review-kind-group='code'] { color: var(--gc-review-kind-code); }
.gc-review-kind-badge[data-review-kind-group='support'] { color: var(--gc-review-kind-support); }
.gc-review-kind-badge[data-review-kind-group='noise'] { color: var(--gc-review-kind-noise); border-style: dashed; }
.gc-review-priority-badge[data-review-priority='primary'] { background: var(--gc-review-primary-bg); color: var(--gc-review-primary); }
.gc-review-priority-badge[data-review-priority='secondary'] { background: var(--gc-review-secondary-bg); color: var(--gc-review-secondary); }
.gc-review-priority-badge[data-review-priority='skim'] { background: var(--gc-review-skim-bg); color: var(--gc-review-skim); }
</style>
