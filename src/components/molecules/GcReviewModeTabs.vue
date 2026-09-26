<script setup lang="ts">
import { REVIEW_MODES, REVIEW_MODE_COPY, REVIEW_MODE_TABS_COPY } from '@/constants/reviewAnalysis'
import { onTablistKeydown } from '@/composables/useTablistKeyboard'
import type { ReviewMode } from '@/constants/reviewAnalysis'

const props = withDefaults(defineProps<{ mode: ReviewMode; planReady?: boolean; working?: boolean }>(), {
  planReady: false,
  working: false,
})
const emit = defineEmits<{ 'update:mode': [mode: ReviewMode] }>()

function hint(mode: ReviewMode): string | null {
  if (mode !== 'constellation') return null
  if (props.working) return REVIEW_MODE_TABS_COPY.working
  return props.planReady ? REVIEW_MODE_TABS_COPY.offer : null
}
</script>

<template>
  <div class="review-mode-tabs" role="tablist" :aria-label="REVIEW_MODE_TABS_COPY.label" @keydown="onTablistKeydown">
    <button
      v-for="option in REVIEW_MODES"
      :key="option"
      type="button"
      role="tab"
      class="review-mode-tab"
      :class="{ active: option === mode }"
      :data-review-mode="option"
      :aria-selected="option === mode"
      :tabindex="option === mode ? 0 : -1"
      :aria-label="REVIEW_MODE_TABS_COPY.select(REVIEW_MODE_COPY[option])"
      @click="emit('update:mode', option)"
    >
      <span class="review-mode-label">{{ REVIEW_MODE_COPY[option] }}</span>
      <span v-if="hint(option)" class="review-mode-hint">{{ hint(option) }}</span>
    </button>
  </div>
</template>

<style scoped>
.review-mode-tabs {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: var(--gc-size-2);
  padding: var(--gc-size-2);
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-10);
  background: var(--gc-elev2);
}
.review-mode-tab {
  display: inline-flex;
  align-items: baseline;
  gap: var(--gc-size-6);
  padding: var(--gc-size-4) var(--gc-size-12);
  border-radius: var(--gc-size-8);
  color: var(--gc-tx3);
  font-size: var(--gc-size-12);
  transition: background var(--gc-review-motion) ease, color var(--gc-review-motion) ease;
}
.review-mode-tab:hover { color: var(--gc-tx2); }
.review-mode-tab.active {
  background: var(--gc-elev);
  color: var(--gc-tx);
  box-shadow: var(--gc-review-node-shadow);
}
.review-mode-tab:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-mode-hint {
  color: var(--gc-ac);
  font-size: var(--gc-size-10);
  letter-spacing: var(--gc-track-badge);
}
</style>
