<script setup lang="ts">
import { computed, ref } from 'vue'

import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_INBOX_SIGNAL_COPY,
  REVIEW_SCORE_COPY,
  REVIEW_SCORE_POPOVER_GAP_PX,
  REVIEW_SCORE_POPOVER_MARGIN_PX,
  REVIEW_SCORE_POPOVER_WIDTH_PX,
  reviewScoreBarPercent,
  reviewScoreText,
} from '@/constants/reviewAnalysis'
import type { InboxScoreComponent } from '@/types/generated/bindings'

const props = defineProps<{ score: number; components: readonly InboxScoreComponent[] }>()

const chip = ref<HTMLElement | null>(null)
const open = ref(false)
const placement = ref<{ top: string; left: string } | null>(null)

const largestContribution = computed(() => props.components
  .reduce((largest, component) => Math.max(largest, Math.abs(component.contribution)), 0))

const breakdown = computed(() => props.components.map((component) => ({
  signal: component.signal,
  available: component.value.kind === 'available',
  text: REVIEW_SCORE_COPY.signalRow(
    REVIEW_INBOX_SIGNAL_COPY[component.signal],
    component.value.kind === 'available' ? reviewScoreText(component.value.rawValue) : REVIEW_SCORE_COPY.unavailableValue,
    reviewScoreText(component.weight),
    reviewScoreText(component.contribution),
  ),
  percent: reviewScoreBarPercent(component.contribution, largestContribution.value),
})))

const scoreText = computed(() => reviewScoreText(props.score))
const summary = computed(() => [
  `${REVIEW_SCORE_COPY.label} ${scoreText.value}`,
  ...breakdown.value.map((entry) => entry.text),
].join('\n'))

function show(): void {
  const anchor = chip.value
  if (anchor === null || breakdown.value.length === 0) return
  const rect = anchor.getBoundingClientRect()
  const left = Math.max(REVIEW_SCORE_POPOVER_MARGIN_PX, rect.right - REVIEW_SCORE_POPOVER_WIDTH_PX)
  placement.value = { top: `${rect.bottom + REVIEW_SCORE_POPOVER_GAP_PX}px`, left: `${left}px` }
  open.value = true
}

function hide(): void {
  open.value = false
  placement.value = null
}
</script>

<template>
  <span
    ref="chip"
    class="score-chip"
    data-ui="pr-inbox.score"
    :title="summary"
    @mouseenter="show"
    @mouseleave="hide"
    @focusin="show"
    @focusout="hide"
  >
    <span class="score-chip-value">{{ scoreText }}</span>
    <Teleport to="body" :disabled="!open">
      <span
        v-if="breakdown.length > 0"
        class="score-popover"
        :data-score-popover-open="open"
        :style="placement ?? undefined"
        aria-hidden="true"
      >
        <span class="score-popover-title">{{ REVIEW_SCORE_COPY.breakdown }}</span>
        <span
          v-for="entry in breakdown"
          :key="entry.signal"
          class="score-popover-row"
          :class="{ 'score-popover-row--unavailable': !entry.available }"
          :title="entry.available ? undefined : REVIEW_ANALYSIS_COPY.rankingUnavailable"
        >
          <span class="score-popover-text">{{ entry.text }}</span>
          <span class="score-popover-bar"><span class="score-popover-fill" :style="{ width: `${entry.percent}%` }" /></span>
        </span>
      </span>
    </Teleport>
  </span>
</template>

<style scoped>
.score-chip {
  position: relative;
  display: inline-flex;
  flex: none;
  align-items: center;
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-14);
  padding: 0 var(--gc-size-6);
  background: var(--gc-elev);
  color: var(--gc-tx2);
}
.score-chip-value {
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-10);
  font-variant-numeric: tabular-nums;
  letter-spacing: var(--gc-track-badge, 0);
}
.score-popover {
  position: fixed;
  z-index: 10;
  display: none;
  width: var(--gc-size-238);
  gap: var(--gc-size-4);
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-8);
  background: var(--gc-island-background);
  box-shadow: var(--gc-island-shadow);
  padding: var(--gc-size-8);
  color: var(--gc-tx2);
  font-size: var(--gc-size-10_5);
}
.score-popover[data-score-popover-open='true'] { display: grid; }
.score-popover-title { color: var(--gc-tx3); font-size: var(--gc-size-10); }
.score-popover-row { display: grid; gap: var(--gc-size-2); }
.score-popover-row--unavailable { opacity: var(--gc-dimmed); }
.score-popover-text { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-variant-numeric: tabular-nums; }
.score-popover-bar { display: block; height: var(--gc-size-2); border-radius: var(--gc-size-2); background: var(--gc-bd); }
.score-popover-fill { display: block; height: 100%; border-radius: var(--gc-size-2); background: var(--gc-ac); }
</style>
