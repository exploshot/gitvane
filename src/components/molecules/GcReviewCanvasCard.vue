<script setup lang="ts">
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcReviewKindBadge from '@/components/atoms/GcReviewKindBadge.vue'
import GcReviewPriorityBadge from '@/components/atoms/GcReviewPriorityBadge.vue'
import { reviewSectionDiffstat } from '@/composables/useReviewSectionStats'
import { REVIEW_ANALYSIS_COPY as copy, REVIEW_CONSTELLATION_COPY } from '@/constants/reviewAnalysis'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { REVIEW_FILE_TREE_PATH_SEPARATOR } from '@/constants/reviewFileTree'
import type { ReviewSection } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  section: ReviewSection
  fileId: string
  path: string
  active?: boolean
  current?: boolean
  expanded?: boolean
  commentCount?: number
  fullDetailAvailable?: boolean
  stepPrevDisabled?: boolean
  stepNextDisabled?: boolean
}>(), {
  active: false,
  current: false,
  expanded: false,
  commentCount: 0,
  fullDetailAvailable: false,
  stepPrevDisabled: false,
  stepNextDisabled: false,
})

const emit = defineEmits<{
  activate: [section: ReviewSection]
  'update:expanded': [expanded: boolean]
  stepPrev: []
  stepNext: []
  openDetail: [trigger: HTMLElement]
}>()

const marks = useReviewMarksStore()
const nodeId = computed(() => ({ kind: 'section' as const, fileId: props.fileId, sectionId: props.section.id }))
const markStatus = computed(() => marks.status(nodeId.value))
const markLabel = computed(() => markStatus.value === 'reviewed' ? REVIEW_DETAIL_PANE_COPY.unmarkReviewed : REVIEW_DETAIL_PANE_COPY.markReviewed)

const label = computed(() => copy.nodeCardLabel(props.path, props.section.title, props.section.explanation))
const anchors = computed(() => copy.sectionAnchors(props.section.changedLineRanges.length))
const diffstat = computed(() => reviewSectionDiffstat(props.section))
const pathSegments = computed(() => props.path.split(REVIEW_FILE_TREE_PATH_SEPARATOR))
const basename = computed(() => pathSegments.value[pathSegments.value.length - 1] ?? props.path)
const dirnameSegments = computed(() => pathSegments.value.slice(0, -1))
const dirname = computed(() => dirnameSegments.value.join(REVIEW_FILE_TREE_PATH_SEPARATOR))
const expandLabel = computed(() => copy.toggleSection(props.section.title, props.expanded))

function openFullDetail(event: MouseEvent): void {
  if (event.currentTarget instanceof HTMLElement) emit('openDetail', event.currentTarget)
}
</script>

<template>
  <article
    class="review-canvas-card"
    :class="{ active, current, expanded }"
    :data-review-mark="markStatus"
    :data-review-canvas-card="section.id"
    :aria-current="current ? 'step' : undefined"
  >
    <div class="review-canvas-header">
      <button type="button" class="review-canvas-surface" :aria-label="label" @click="emit('activate', section)">
        <span class="review-canvas-heading">
          <span class="review-canvas-dot" :data-review-priority="section.reviewPriority" aria-hidden="true" />
          <span class="review-canvas-basename" :title="basename">{{ basename }}</span>
          <GcReviewKindBadge :kind="section.changeKind" />
        </span>
        <span class="review-canvas-title" :title="section.title">{{ section.title }}</span>
        <span class="review-canvas-stats">
          <GcReviewPriorityBadge :priority="section.reviewPriority" />
          <span class="review-canvas-anchors">{{ anchors }}</span>
          <span class="review-canvas-diffstat">
            <span class="review-canvas-added">+{{ diffstat.added }}</span>
            <span class="review-canvas-removed">&minus;{{ diffstat.removed }}</span>
          </span>
          <span v-if="commentCount > 0" class="review-canvas-comments">
            <GcIcon name="messageSquare" size="tiny" />{{ commentCount }}
          </span>
        </span>
        <span class="review-canvas-explanation" :title="section.explanation">{{ section.explanation }}</span>
        <span v-if="dirnameSegments.length > 0" class="review-canvas-dirname" :title="dirname"><span
          v-for="(segment, index) in dirnameSegments"
          :key="index"
          class="review-canvas-dirname-segment"
        >{{ index === 0 ? segment : `${REVIEW_FILE_TREE_PATH_SEPARATOR}${segment}` }}</span></span>
      </button>
      <div class="review-canvas-actions">
        <button
          type="button"
          class="review-canvas-reviewed"
          :disabled="marks.pending || marks.scope === null"
          :aria-label="markLabel"
          :title="markStatus === 'olderHead' ? REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead : markLabel"
          @click="marks.toggle(nodeId)"
        >
          <GcIcon name="check" size="tiny" />
        </button>
        <span v-if="markStatus === 'olderHead'" class="review-canvas-older-head">{{ REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead }}</span>
        <button
          v-if="fullDetailAvailable"
          type="button"
          class="review-canvas-open-detail"
          :aria-label="REVIEW_DETAIL_PANE_COPY.openFullDiff"
          :title="REVIEW_DETAIL_PANE_COPY.openFullDiff"
          @click="openFullDetail"
        >
          <GcIcon name="maximize2" size="tiny" aria-hidden="true" />
        </button>
      </div>
    </div>
    <button
      type="button"
      class="review-canvas-step review-canvas-step-prev"
      :aria-label="REVIEW_CONSTELLATION_COPY.previousStep"
      :disabled="stepPrevDisabled"
      @click="emit('stepPrev')"
    >
      <GcIcon name="chevronLeft" size="tiny" />
    </button>
    <button
      type="button"
      class="review-canvas-step review-canvas-step-next"
      :aria-label="REVIEW_CONSTELLATION_COPY.nextStep"
      :disabled="stepNextDisabled"
      @click="emit('stepNext')"
    >
      <GcIcon name="chevronRight" size="tiny" />
    </button>
    <button
      type="button"
      class="review-canvas-expand"
      :aria-label="expandLabel"
      :aria-expanded="expanded"
      @click="emit('update:expanded', !expanded)"
    >
      <GcIcon name="chevron" size="tiny" />
    </button>
    <div v-if="expanded" class="review-canvas-expanded">
      <slot name="expanded" />
    </div>
  </article>
</template>

<style scoped>
.review-canvas-card {
  position: relative;
  display: grid;
  grid-template-rows: minmax(0, 1fr);
  gap: var(--gc-size-8);
  align-content: start;
  width: 100%;
  height: 100%;
  border: var(--gc-size-1) solid var(--gc-review-node-border);
  border-radius: var(--gc-review-node-radius);
  background: var(--gc-review-node-bg);
  box-shadow: var(--gc-review-node-shadow);
  transition: border-color var(--gc-review-motion) ease, background var(--gc-review-motion) ease;
}
.review-canvas-card.expanded { grid-template-rows: minmax(0, var(--gc-review-card-height)) minmax(0, 1fr); }
.review-canvas-card.active { background: var(--gc-review-node-bg-active); border-color: var(--gc-ac); }
.review-canvas-card[data-review-mark='reviewed'] { border-color: var(--gc-ac); }
.review-canvas-card[data-review-mark='olderHead'] { border-style: dashed; }
.review-canvas-older-head { color: var(--gc-tx2); font-size: var(--gc-size-10_5); }
.review-canvas-card.current { box-shadow: 0 0 0 var(--gc-size-2) var(--gc-review-anchor-ring); }
.review-canvas-header { display: flex; min-width: 0; min-height: 0; max-height: 100%; overflow: hidden; align-items: flex-start; gap: var(--gc-size-8); }
.review-canvas-surface {
  display: grid;
  flex: 1 1 auto;
  gap: var(--gc-size-8);
  align-content: start;
  min-width: 0;
  padding: var(--gc-size-16) var(--gc-size-18);
  text-align: left;
}
.review-canvas-surface:hover { background: var(--gc-elev); }
.review-canvas-surface:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(var(--gc-size-2) * -1); }
.review-canvas-heading { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-4); min-width: 0; }
.review-canvas-dot { width: var(--gc-size-6); height: var(--gc-size-6); border-radius: 50%; }
.review-canvas-dot[data-review-priority='primary'] { background: var(--gc-review-primary); }
.review-canvas-dot[data-review-priority='secondary'] { background: var(--gc-review-secondary); }
.review-canvas-dot[data-review-priority='skim'] { background: var(--gc-review-skim); }
.review-canvas-basename {
  overflow: hidden;
  flex: 1 1 auto;
  min-width: 0;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--gc-tx);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11_5);
  font-weight: 600;
}
.review-canvas-title {
  display: -webkit-box;
  overflow: hidden;
  max-width: var(--gc-review-card-measure);
  color: var(--gc-tx);
  font-size: var(--gc-size-12_5);
  font-weight: 600;
  hyphens: none;
  line-height: var(--gc-line-identity);
  overflow-wrap: break-word;
  word-break: normal;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: var(--gc-review-card-title-lines);
}
.review-canvas-stats { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-6); }
.review-canvas-anchors { color: var(--gc-tx2); font-size: var(--gc-size-10_5); }
.review-canvas-diffstat { display: flex; gap: var(--gc-size-4); font-family: var(--gc-font-mono); font-size: var(--gc-size-10_5); font-variant-numeric: tabular-nums; }
.review-canvas-added { color: var(--gc-review-kind-code); }
.review-canvas-removed { color: var(--gc-tx2); }
.review-canvas-comments { display: inline-flex; align-items: center; gap: var(--gc-size-2); color: var(--gc-tx2); font-size: var(--gc-size-10_5); }
.review-canvas-explanation {
  display: -webkit-box;
  overflow: hidden;
  max-width: var(--gc-review-card-measure);
  color: var(--gc-tx2);
  font-size: var(--gc-size-11);
  hyphens: none;
  line-height: var(--gc-line-description);
  overflow-wrap: break-word;
  word-break: normal;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}
.review-canvas-dirname {
  display: flex;
  flex-wrap: wrap;
  max-width: var(--gc-review-card-measure);
  min-width: 0;
  color: var(--gc-tx2);
  font-size: var(--gc-size-10_5);
  line-height: var(--gc-line-description);
  overflow-wrap: normal;
  word-break: keep-all;
}
.review-canvas-dirname-segment {
  overflow: hidden;
  max-width: 100%;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.review-canvas-actions { display: inline-flex; flex: none; align-items: center; gap: var(--gc-size-4); padding: var(--gc-size-16) var(--gc-size-8) 0 0; }
.review-canvas-reviewed {
  display: grid;
  place-items: center;
  width: var(--gc-size-18);
  height: var(--gc-size-18);
  border: var(--gc-size-1) solid var(--gc-bd2);
  border-radius: 50%;
  background: var(--gc-panel);
  color: var(--gc-tx2);
}
.review-canvas-open-detail {
  display: grid;
  place-items: center;
  width: var(--gc-size-18);
  height: var(--gc-size-18);
  border: var(--gc-size-1) solid var(--gc-bd2);
  border-radius: 50%;
  background: var(--gc-panel);
  color: var(--gc-tx2);
}
.review-canvas-open-detail:hover,
.review-canvas-open-detail:focus-visible { color: var(--gc-ac2); }
.review-canvas-reviewed:disabled { opacity: 0.5; cursor: not-allowed; }
.review-canvas-step {
  position: absolute;
  top: 50%;
  display: grid;
  place-items: center;
  width: var(--gc-size-18);
  height: var(--gc-size-18);
  transform: translateY(-50%);
  border: var(--gc-size-1) solid var(--gc-bd2);
  border-radius: 50%;
  background: var(--gc-panel);
  color: var(--gc-tx2);
}
.review-canvas-step:disabled { opacity: 0.4; cursor: not-allowed; }
.review-canvas-step-prev { left: calc(var(--gc-size-18) * -0.5); }
.review-canvas-step-next { right: calc(var(--gc-size-18) * -0.5); }
.review-canvas-expand {
  position: absolute;
  bottom: calc(var(--gc-size-18) * -0.5);
  left: 50%;
  display: grid;
  place-items: center;
  width: var(--gc-size-18);
  height: var(--gc-size-18);
  transform: translateX(-50%);
  border: var(--gc-size-1) solid var(--gc-bd2);
  border-radius: 50%;
  background: var(--gc-panel);
  color: var(--gc-tx2);
}
.review-canvas-expand[aria-expanded='true'] { transform: translateX(-50%) rotate(180deg); }
.review-canvas-expanded { grid-column: 1 / -1; min-height: 0; overflow: auto; border-top: var(--gc-size-1) solid var(--gc-bd2); padding: var(--gc-size-10) var(--gc-size-18); }
</style>
