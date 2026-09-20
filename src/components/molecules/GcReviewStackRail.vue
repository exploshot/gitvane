<script setup lang="ts">
import { computed } from 'vue'

import GcReviewPriorityBadge from '@/components/atoms/GcReviewPriorityBadge.vue'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import {
  REVIEW_ANALYSIS_COPY as copy,
  REVIEW_PRIORITY_ORDER,
  REVIEW_STACK_OVERSCAN_ROWS,
  REVIEW_STACK_ROW_HEIGHT_PX,
  REVIEW_STACK_VISIBLE_ROWS,
} from '@/constants/reviewAnalysis'
import type { ReviewAnalysis, ReviewPriority, ReviewStack } from '@/types/generated/bindings'

interface StackRow {
  stack: ReviewStack
  ordinal: string
  priority: ReviewPriority
  fileCount: number
  changedLineCount: number | null
}

const props = defineProps<{ analysis: ReviewAnalysis; selectedStackId: string | null }>()

const emit = defineEmits<{ select: [stack: ReviewStack] }>()

const rows = computed<readonly StackRow[]>(() => {
  const filesById = new Map(props.analysis.files.map((file) => [file.id, file]))
  return props.analysis.stacks.map((stack, index) => {
    let priorityRank = REVIEW_PRIORITY_ORDER.length - 1
    let changedLineCount: number | null = 0
    let fileCount = 0
    for (const fileId of stack.fileIds) {
      const file = filesById.get(fileId)
      if (file === undefined) continue
      fileCount += 1
      const rank = REVIEW_PRIORITY_ORDER.indexOf(file.reviewPriority)
      if (rank >= 0 && rank < priorityRank) priorityRank = rank
      if (file.lineCoverage.kind !== 'complete') changedLineCount = null
      else if (changedLineCount !== null) {
        for (const section of file.sectionTree?.sections ?? []) {
          for (const range of section.changedLineRanges) changedLineCount += Math.max(0, range.lineEnd - range.lineStart) + 1
        }
      }
    }
    return {
      stack,
      ordinal: copy.stackOrdinal(index),
      priority: REVIEW_PRIORITY_ORDER[priorityRank] ?? 'skim',
      fileCount,
      changedLineCount,
    }
  })
})

const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(
  rows, REVIEW_STACK_ROW_HEIGHT_PX, REVIEW_STACK_OVERSCAN_ROWS,
)
</script>

<template>
  <div
    ref="containerRef"
    class="review-stack-rail"
    role="group"
    :aria-label="copy.stackRail"
    :style="{ maxHeight: `${REVIEW_STACK_ROW_HEIGHT_PX * REVIEW_STACK_VISIBLE_ROWS}px` }"
    @scroll="onScroll"
  >
    <div class="review-stack-track" :style="{ height: `${totalHeightPx}px` }">
      <div
        v-for="(row, index) in visibleItems"
        :key="row.stack.id"
        class="review-stack-slot"
        :style="{ top: `${(range.first + index) * REVIEW_STACK_ROW_HEIGHT_PX}px`, height: `${REVIEW_STACK_ROW_HEIGHT_PX}px` }"
      >
        <button
          type="button"
          class="review-stack-row"
          :data-review-stack="row.stack.id"
          :data-review-priority="row.priority"
          :aria-current="row.stack.id === selectedStackId ? 'true' : undefined"
          :aria-label="copy.selectStack(row.stack.title)"
          :title="row.stack.explanation"
          @click="emit('select', row.stack)"
        >
          <span class="review-stack-bar" aria-hidden="true" />
          <span class="review-stack-ordinal" aria-hidden="true">{{ row.ordinal }}</span>
          <span class="review-stack-copy">
            <span class="review-stack-title">{{ row.stack.title }}</span>
            <span class="review-stack-explanation">{{ row.stack.explanation }}</span>
          </span>
          <span class="review-stack-trailing">
            <GcReviewPriorityBadge :priority="row.priority" />
            <span class="review-stack-counts">{{ copy.stackCounts(row.fileCount, row.changedLineCount) }}</span>
          </span>
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.review-stack-rail { position: relative; overflow-y: auto; }
.review-stack-track { position: relative; }
.review-stack-slot { position: absolute; right: 0; left: 0; }
.review-stack-row {
  display: grid;
  align-items: center;
  gap: var(--gc-size-8);
  grid-template-columns: var(--gc-size-2) var(--gc-size-18) minmax(0, 1fr) auto;
  width: 100%;
  height: 100%;
  border-bottom: var(--gc-size-1) solid var(--gc-bd2);
  padding: 0 var(--gc-size-10) 0 0;
  text-align: left;
}
.review-stack-row:hover { background: var(--gc-elev); }
.review-stack-row:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(var(--gc-size-1) * -1); }
.review-stack-row[aria-current='true'] { background: var(--gc-acbg); }
.review-stack-bar { width: var(--gc-size-2); height: 100%; border-radius: var(--gc-size-2); }
.review-stack-row[data-review-priority='primary'] .review-stack-bar { background: var(--gc-review-primary); }
.review-stack-row[data-review-priority='secondary'] .review-stack-bar { background: var(--gc-review-secondary); }
.review-stack-row[data-review-priority='skim'] .review-stack-bar { background: var(--gc-review-skim); }
.review-stack-row[aria-current='true'] .review-stack-bar { background: var(--gc-ac); }
.review-stack-ordinal { color: var(--gc-tx3); font-family: var(--gc-font-mono); font-size: var(--gc-size-11); font-variant-numeric: tabular-nums; }
.review-stack-copy { display: grid; min-width: 0; gap: var(--gc-size-2); }
.review-stack-title {
  display: -webkit-box;
  overflow: hidden;
  color: var(--gc-tx);
  font-size: var(--gc-size-13);
  font-weight: 600;
  line-height: var(--gc-line-identity);
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}
.review-stack-explanation {
  overflow: hidden;
  color: var(--gc-tx3);
  font-size: var(--gc-size-11_5);
  line-height: var(--gc-line-identity);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.review-stack-trailing { display: grid; flex: none; justify-items: end; gap: var(--gc-size-3); }
.review-stack-counts { color: var(--gc-tx3); font-size: var(--gc-size-10_5); white-space: nowrap; }
</style>
