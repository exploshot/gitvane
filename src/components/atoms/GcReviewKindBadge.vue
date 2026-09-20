<script setup lang="ts">
import { computed } from 'vue'

import { REVIEW_CHANGE_KIND_GROUPS, REVIEW_CHANGE_KIND_LABELS } from '@/constants/reviewAnalysis'
import type { ReviewChangeKind } from '@/types/generated/bindings'

const props = defineProps<{ kind: ReviewChangeKind }>()

const group = computed(() => REVIEW_CHANGE_KIND_GROUPS[props.kind])
</script>

<template>
  <span class="gc-review-kind-badge" :data-review-kind="kind" :data-review-kind-group="group">{{ REVIEW_CHANGE_KIND_LABELS[kind] }}</span>
</template>

<style scoped>
.gc-review-kind-badge {
  display: inline-flex;
  flex: none;
  align-items: center;
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-20);
  padding: var(--gc-size-2) var(--gc-size-7);
  font-size: var(--gc-size-10_5);
  font-weight: 600;
  letter-spacing: var(--gc-track-badge);
  line-height: var(--gc-line-identity);
  text-transform: uppercase;
}
.gc-review-kind-badge[data-review-kind-group='code'] { color: var(--gc-review-kind-code); }
.gc-review-kind-badge[data-review-kind-group='support'] { color: var(--gc-review-kind-support); }
.gc-review-kind-badge[data-review-kind-group='noise'] { color: var(--gc-review-kind-noise); border-style: dashed; }
</style>
