<script setup lang="ts">
import { computed } from 'vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'

import { REVIEW_DENSITY_COPY as copy, REVIEW_DENSITY_OPTIONS } from '@/constants/reviewAnalysis'
import type { ReviewDensity } from '@/types/generated/bindings'

const props = defineProps<{ density: ReviewDensity; shown: number; folded: number; busy: boolean }>()

const emit = defineEmits<{ 'update:density': [density: ReviewDensity] }>()

const selectedHint = computed(() => REVIEW_DENSITY_OPTIONS.find(option => option.value === props.density)?.hint ?? '')
const countLabel = computed(() => props.folded === 0 ? copy.foldedNone : copy.shownFolded(props.shown, props.folded))
function choose(density: ReviewDensity): void {
  if (props.busy || density === props.density) return
  emit('update:density', density)
}
</script>

<template>
  <div class="review-density-control">
    <p class="review-density-label">{{ copy.label }}</p>
    <GcSegmentedControl class="review-density-options" :label="copy.groupLabel" :model-value="density"
      :options="REVIEW_DENSITY_OPTIONS" :disabled="busy" selection-role="radiogroup" layout="equal"
      @update:model-value="choose" />
    <p class="review-density-hint">{{ selectedHint }}</p>
    <p class="review-density-count" aria-live="polite">{{ countLabel }}</p>
  </div>
</template>

<style scoped>
.review-density-control { display: grid; gap: var(--gc-size-4); padding: var(--gc-size-10); border-top: var(--gc-size-1) solid var(--gc-bd2); }
.review-density-label { color: var(--gc-tx3); font-size: var(--gc-size-10_5); font-weight: 600; letter-spacing: var(--gc-track-badge); text-transform: uppercase; }
.review-density-options { width: 100%; }
.review-density-hint { color: var(--gc-tx3); font-size: var(--gc-size-10_5); line-height: var(--gc-line-body); }
.review-density-count { color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
</style>
