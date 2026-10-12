<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed } from 'vue'

import GcDiffLayoutToggle from '@/components/molecules/GcDiffLayoutToggle.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { scopeHunksToChangedRanges } from '@/composables/useReviewSectionHunks'
import { REVIEW_CANVAS_CARD_COPY, REVIEW_CANVAS_CARD_PREVIEW_LINES } from '@/constants/reviewCanvas'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { REVIEW_ANALYSIS_COPY as copy, REVIEW_CONSTELLATION_COPY, REVIEW_CANVAS_NODE_COPY, REVIEW_CHANGE_KIND_GROUPS, REVIEW_CHANGE_KIND_LABELS, REVIEW_KIND_TONES } from '@/constants/reviewAnalysis'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { useSettingsStore } from '@/stores/settings'
import type { DiffFile, ReviewDensity, ReviewSection } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  density?: ReviewDensity
  stepNumber?: number
  diff?: DiffFile | null
  diffLoading?: boolean
  diffError?: string | null
  section: ReviewSection
  fileId: string
  path: string
  active?: boolean
  current?: boolean
  expanded?: boolean
  fullDetailAvailable?: boolean
  stepPrevDisabled?: boolean
  stepNextDisabled?: boolean
}>(), {
  density: '1x',
  stepNumber: undefined,
  diff: null,
  diffLoading: false,
  diffError: null,
  active: false,
  current: false,
  expanded: false,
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
const settings = useSettingsStore()
const nodeId = computed(() => ({ kind: 'section' as const, fileId: props.fileId, sectionId: props.section.id }))
const markStatus = computed(() => marks.status(nodeId.value))
const markLabel = computed(() => markStatus.value === 'reviewed' ? REVIEW_DETAIL_PANE_COPY.unmarkReviewed : REVIEW_DETAIL_PANE_COPY.markReviewed)

const label = computed(() => copy.nodeCardLabel(props.path, props.section.title, props.section.explanation))
const pathLabel = computed(() => REVIEW_CANVAS_CARD_COPY.pathLine(props.path, props.section.changedLineRanges[0]?.lineStart ?? null))
const basename = computed(() => props.path.split('/').at(-1) ?? props.path)
const directory = computed(() => props.path.slice(0, props.path.length - basename.value.length))
const expandLabel = computed(() => copy.toggleSection(props.section.title, props.expanded))

const previewHunks = computed(() => scopeHunksToChangedRanges(props.diff?.hunks ?? [], props.section.changedLineRanges).visible)
const previewPending = computed(() => props.diffLoading || (props.diff === null && props.diffError === null))

function openFullDetail(event: MouseEvent): void {
  if (event.currentTarget instanceof HTMLElement) emit('openDetail', event.currentTarget)
}
</script>

<template>
  <article
    class="review-canvas-card"
    :class="{ active, current, expanded }"
    :data-density="density"
    :data-review-mark="markStatus"
    :data-review-canvas-card="section.id"
    :aria-current="current ? 'step' : undefined"
  >
    <div class="review-canvas-header">
      <GcButton unstyled type="button" class="review-canvas-surface" :aria-label="label" @click="emit('activate', section)">
        <span class="review-canvas-heading">
          <span v-if="stepNumber !== undefined" class="review-canvas-step-number" :aria-label="REVIEW_CANVAS_CARD_COPY.step(stepNumber)">{{ stepNumber }}</span>
          <span class="review-canvas-dot" :data-review-priority="section.reviewPriority" aria-hidden="true" />
          <GcStatusPill :tone="REVIEW_KIND_TONES[REVIEW_CHANGE_KIND_GROUPS[section.changeKind]]" :label="REVIEW_CHANGE_KIND_LABELS[section.changeKind]" :data-review-kind="section.changeKind" :data-review-kind-group="REVIEW_CHANGE_KIND_GROUPS[section.changeKind]" />
        </span>
        <span class="review-canvas-path" :title="pathLabel"><strong class="review-canvas-basename">{{ basename }}</strong><span class="review-canvas-directory">{{ directory }}</span></span>
        <span class="review-canvas-title" :title="section.title">{{ section.title }}</span>
        <span class="review-canvas-explanation">{{ section.explanation }}</span>
      </GcButton>
      <div class="review-canvas-actions">
        <GcDiffLayoutToggle />
        <GcButton
          size="roundIcon" variant="roundSurface" type="button"
          class="review-canvas-reviewed"
          :disabled="marks.pending || marks.scope === null"
          :aria-label="markLabel"
          :aria-pressed="markStatus === 'reviewed'"
          :title="markStatus === 'olderHead' ? REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead : markStatus === 'changed' ? REVIEW_DETAIL_PANE_COPY.changedSinceReview : markLabel"
          @click="marks.toggle(nodeId)"
        >
          <GcIcon name="check" size="tiny" />
        </GcButton>
        <span v-if="markStatus === 'olderHead'" class="review-canvas-older-head">{{ REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead }}</span>
        <span v-if="markStatus === 'changed'" class="review-canvas-older-head">{{ REVIEW_DETAIL_PANE_COPY.changedSinceReview }}</span>
        <span v-if="markStatus === 'new'" class="review-canvas-older-head">{{ REVIEW_DETAIL_PANE_COPY.newSinceReview }}</span>
        <GcButton size="roundIcon" variant="roundSurface"
          v-if="fullDetailAvailable"
          type="button"
          class="review-canvas-open-detail"
          :aria-label="REVIEW_DETAIL_PANE_COPY.openFullDiff"
          :title="REVIEW_DETAIL_PANE_COPY.openFullDiff"
          @click="openFullDetail"
        >
          <GcIcon name="maximize2" size="tiny" aria-hidden="true" />
        </GcButton>
      </div>
    </div>
    <div v-if="density === '10x' && !expanded && !diffError" class="review-canvas-preview" data-review-canvas-no-pan :aria-busy="previewPending">
      <div v-if="previewPending" class="review-canvas-preview-pending" aria-hidden="true">
        <span v-for="line in REVIEW_CANVAS_CARD_PREVIEW_LINES" :key="line" class="review-canvas-preview-skeleton-line" />
      </div>
      <GcVirtualDiff v-else-if="previewHunks.length > 0" :hunks="previewHunks" :mode="settings.diffLayout" :context-key="`${fileId}:${section.id}`" :file-path="path" />
      <GcEmptyState v-else icon="fileDiff" :line="REVIEW_CANVAS_NODE_COPY.diffEmpty" />
    </div>
    <GcButton size="roundStep" variant="raised"
      type="button"
      class="review-canvas-step review-canvas-step-prev"
      :aria-label="REVIEW_CONSTELLATION_COPY.previousStep"
      :disabled="stepPrevDisabled"
      @click="emit('stepPrev')"
    >
      <GcIcon name="chevronLeft" />
    </GcButton>
    <GcButton size="roundStep" variant="raised"
      type="button"
      class="review-canvas-step review-canvas-step-next"
      :aria-label="REVIEW_CONSTELLATION_COPY.nextStep"
      :disabled="stepNextDisabled"
      @click="emit('stepNext')"
    >
      <GcIcon name="chevronRight" />
    </GcButton>
    <GcButton size="roundIcon" variant="roundSurface"
      type="button"
      class="review-canvas-expand"
      :aria-label="expandLabel"
      :aria-expanded="expanded"
      @click="emit('update:expanded', !expanded)"
    >
      <GcIcon name="chevron" size="tiny" />
    </GcButton>
    <div v-if="expanded" class="review-canvas-expanded">
      <slot name="expanded" />
    </div>
  </article>
</template>

<style scoped>
.review-canvas-card {
  position: relative;
  display: grid;
  grid-template-rows: var(--gc-review-card-header-height) minmax(0, 1fr);
  gap: 0;
  align-content: start;
  width: 100%;
  height: 100%;
  border: var(--gc-size-1) solid var(--gc-review-node-border);
  border-radius: var(--gc-review-node-radius);
  background: var(--gc-review-node-bg);
  box-shadow: var(--gc-review-node-shadow);
  transition: border-color var(--gc-review-motion) ease, background var(--gc-review-motion) ease;
}
.review-canvas-card.expanded { grid-template-rows: var(--gc-review-card-header-height) minmax(0, 1fr); }
.review-canvas-card.active { background: var(--gc-review-node-bg-active); border-color: var(--gc-ac); }
.review-canvas-card[data-review-mark='reviewed'] { border-color: var(--gc-ac); }
.review-canvas-card[data-review-mark='olderHead'] { border-color: var(--gc-amber); }
.review-canvas-card[data-review-mark='changed'] { border-color: var(--gc-amber); }
.review-canvas-card[data-review-mark='changed'] { --gc-review-addition-background: color-mix(in srgb, var(--gc-amber) 18%, transparent); }
.review-canvas-card[data-review-mark='changed'] :deep(.split-row > [data-origin='addition']) { background: var(--gc-review-addition-background); }
.review-canvas-card { --gc-review-new-line-background: color-mix(in srgb, var(--gc-amber) 18%, transparent); }
.review-canvas-older-head { position: absolute; right: var(--gc-size-8); bottom: var(--gc-size-8); z-index: 1; border-radius: var(--gc-size-6); background: var(--gc-panel); padding: var(--gc-size-2) var(--gc-size-6); color: var(--gc-amber); font-size: var(--gc-size-10_5); }
.review-canvas-card.current { box-shadow: 0 0 0 var(--gc-size-2) var(--gc-review-anchor-ring); }
.review-canvas-header { display: flex; min-width: 0; min-height: 0; max-height: 100%; overflow: hidden; align-items: flex-start; gap: var(--gc-size-8); }
.review-canvas-surface {
  display: grid;
  flex: 1 1 auto;
  gap: var(--gc-size-4);
  align-content: start;
  min-width: 0;
  padding: var(--gc-size-8) var(--gc-size-12);
  text-align: left;
}
.review-canvas-surface:hover { background: var(--gc-elev); }
.review-canvas-surface:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(var(--gc-size-2) * -1); }
.review-canvas-heading { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-4); min-width: 0; }
.review-canvas-dot { width: var(--gc-size-6); height: var(--gc-size-6); border-radius: 50%; }
.review-canvas-dot[data-review-priority='primary'] { background: var(--gc-review-primary); }
.review-canvas-dot[data-review-priority='secondary'] { background: var(--gc-review-secondary); }
.review-canvas-dot[data-review-priority='skim'] { background: var(--gc-review-skim); }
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
  -webkit-line-clamp: 2;
}
.review-canvas-path {
  display: flex;
  min-width: 0;
  gap: var(--gc-size-4);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11);
  line-height: var(--gc-line-description);
  white-space: nowrap;
}
.review-canvas-basename { flex: none; max-width: 100%; overflow: hidden; color: var(--gc-tx); text-overflow: ellipsis; direction: rtl; text-align: left; }
.review-canvas-directory { min-width: 0; overflow: hidden; color: var(--gc-tx3); text-overflow: ellipsis; direction: rtl; text-align: left; }
.review-canvas-explanation { display: -webkit-box; overflow: hidden; color: var(--gc-tx2); font-size: var(--gc-size-11); line-height: var(--gc-line-description); -webkit-box-orient: vertical; -webkit-line-clamp: 2; }
.review-canvas-actions { display: inline-flex; flex: none; align-items: center; gap: var(--gc-size-4); padding: var(--gc-size-10) var(--gc-size-8) 0 0; }
.review-canvas-open-detail:hover,
.review-canvas-open-detail:focus-visible { color: var(--gc-ac2); }
.review-canvas-step {
  position: absolute;
  top: 50%;
  z-index: 1;
  transform: translateY(-50%);
  box-shadow: 0 var(--gc-size-2) var(--gc-size-8) var(--gc-shadow);
  opacity: 0;
  pointer-events: none;
  transition: opacity var(--gc-review-motion) ease, border-color var(--gc-review-motion) ease, color var(--gc-review-motion) ease;
}
.review-canvas-card.current .review-canvas-step,
.review-canvas-card:hover .review-canvas-step,
.review-canvas-step:focus-visible { opacity: 1; pointer-events: auto; }
.review-canvas-step:not(:disabled):hover { border-color: var(--gc-ac); color: var(--gc-ac2); }
.review-canvas-card .review-canvas-step:disabled { opacity: 0; pointer-events: none; }
.review-canvas-step-prev { left: calc(var(--gc-size-28) * -0.5); }
.review-canvas-step-next { right: calc(var(--gc-size-28) * -0.5); }
.review-canvas-expand {
  position: absolute;
  bottom: calc(var(--gc-size-18) * -0.5);
  left: 50%;
  transform: translateX(-50%);
}
.review-canvas-expand[aria-expanded='true'] { transform: translateX(-50%) rotate(180deg); }
.review-canvas-expanded { grid-column: 1 / -1; min-height: 0; overflow: auto; border-top: var(--gc-size-1) solid var(--gc-bd2); padding: var(--gc-size-10) var(--gc-size-18); }
.review-canvas-card[data-density='0.1x'] { grid-template-rows: minmax(0, 1fr); }
.review-canvas-card[data-density='0.1x'] .review-canvas-path { display: none; }
.review-canvas-card[data-density='0.1x'] .review-canvas-surface { padding: var(--gc-size-6) var(--gc-size-8); gap: var(--gc-size-2); }
.review-canvas-card[data-density='0.1x'] .review-canvas-title { font-size: var(--gc-size-11); }
.review-canvas-card[data-density='0.1x'] .review-canvas-actions { padding-top: var(--gc-size-6); }
.review-canvas-step-number {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: var(--gc-size-18);
  height: var(--gc-size-16);
  border-radius: var(--gc-size-8);
  background: var(--gc-elev2);
  padding: 0 var(--gc-size-4);
  color: var(--gc-tx);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-10);
}
.review-canvas-card.current .review-canvas-step-number { background: var(--gc-ac); color: var(--gc-panel); }
.review-canvas-card[data-review-mark='reviewed'] .review-canvas-reviewed { color: var(--gc-review-kind-code); }
.review-canvas-preview {
  --gc-review-gutter-width: var(--gc-size-24);
  min-height: 0;
  overflow: hidden;
  border-top: var(--gc-size-1) solid var(--gc-bd);
  border-radius: 0 0 var(--gc-review-node-radius) var(--gc-review-node-radius);
  background: var(--gc-review-canvas-bg);
  user-select: text;
}
.review-canvas-preview-pending { display: grid; align-content: start; gap: var(--gc-size-8); height: 100%; padding: var(--gc-size-10); }
.review-canvas-preview-skeleton-line { height: var(--gc-size-12); border-radius: var(--gc-size-4); background: var(--gc-elev2); }
</style>
