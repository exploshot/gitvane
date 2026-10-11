<script setup lang="ts">
import GcBareButton from '@/components/atoms/GcBareButton.vue'
import GcCanvasNodeCard from '@/components/molecules/GcCanvasNodeCard.vue'
import { computed, ref, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcReviewKindBadge from '@/components/atoms/GcReviewKindBadge.vue'
import GcReviewPriorityBadge from '@/components/atoms/GcReviewPriorityBadge.vue'
import {
  REVIEW_ANALYSIS_COPY as copy,
  REVIEW_DISCLOSURE_ICONS,
  REVIEW_NODE_PREVIEW_LINES,
} from '@/constants/reviewAnalysis'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import type { ReviewAnchor, ReviewSection } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  path: string
  fileId: string
  section: ReviewSection
  expanded: boolean
  selectedAnchor?: ReviewAnchor | null
}>(), { selectedAnchor: null })

const emit = defineEmits<{
  toggle: []
  selectAnchor: [anchor: ReviewAnchor]
}>()

const marks = useReviewMarksStore()
const nodeId = computed(() => ({ kind: 'section' as const, fileId: props.fileId, sectionId: props.section.id }))
const markStatus = computed(() => marks.status(nodeId.value))
const markLabel = computed(() => markStatus.value === 'reviewed' ? REVIEW_DETAIL_PANE_COPY.unmarkReviewed : REVIEW_DETAIL_PANE_COPY.markReviewed)
const showAllAnchors = ref(false)
watch(() => props.section.id, () => { showAllAnchors.value = false })

const anchors = computed(() => props.section.changedLineRanges)
const previewAnchors = computed(() => {
  if (!props.expanded) return anchors.value.slice(0, 1)
  return showAllAnchors.value ? anchors.value : anchors.value.slice(0, REVIEW_NODE_PREVIEW_LINES)
})
const hiddenAnchorCount = computed(() => anchors.value.length - previewAnchors.value.length)
const canRevealAnchors = computed(() => props.expanded && hiddenAnchorCount.value > 0)
const label = computed(() => copy.nodeCardLabel(props.path, props.section.title, props.section.explanation))

function anchorLabel(anchor: ReviewAnchor): string {
  return anchor.lineStart === anchor.lineEnd ? `L${anchor.lineStart}` : `L${anchor.lineStart}–${anchor.lineEnd}`
}

function isSelected(anchor: ReviewAnchor): boolean {
  const selected = props.selectedAnchor
  return selected !== null && selected.filePath === anchor.filePath && selected.side === anchor.side
    && selected.lineStart === anchor.lineStart && selected.lineEnd === anchor.lineEnd
}
</script>

<template>
  <GcCanvasNodeCard class="review-node-card" :data-review-mark="markStatus" :data-review-node="section.id" :data-review-node-expanded="expanded" :aria-label="label">
    <header class="review-node-banner">
      <span class="review-node-dot" :data-review-priority="section.reviewPriority" aria-hidden="true" />
      <GcBareButton
        type="button"
        class="review-node-disclosure"
        :aria-expanded="expanded"
        :aria-label="copy.toggleSection(section.title, expanded)"
        @click="emit('toggle')"
      >
        <GcIcon :name="expanded ? REVIEW_DISCLOSURE_ICONS.expanded : REVIEW_DISCLOSURE_ICONS.collapsed" size="branch" />
      </GcBareButton>
      <span class="review-node-title" :title="section.title">{{ section.title }}</span>
      <GcBareButton type="button" :disabled="marks.pending || marks.scope === null" :aria-label="markLabel" :title="markStatus === 'olderHead' ? REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead : markLabel" @click="marks.toggle(nodeId)">{{ markStatus === 'olderHead' ? REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead : markLabel }}</GcBareButton>
    </header>
    <div class="review-node-meta">
      <GcReviewKindBadge :kind="section.changeKind" />
      <GcReviewPriorityBadge :priority="section.reviewPriority" />
    </div>
    <div
      v-if="previewAnchors.length > 0"
      class="review-node-preview"
      :aria-label="copy.sectionAnchors(anchors.length)"
    >
      <GcBareButton
        v-for="anchor in previewAnchors"
        :key="`${anchor.side}:${anchor.lineStart}:${anchor.lineEnd}`"
        type="button"
        class="review-node-anchor"
        :data-review-anchor-selected="isSelected(anchor)"
        :aria-label="copy.selectAnchor(anchor.lineStart, anchor.lineEnd)"
        @click="emit('selectAnchor', anchor)"
      >{{ anchorLabel(anchor) }}</GcBareButton>
      <GcBareButton
        v-if="canRevealAnchors"
        type="button"
        class="review-node-more"
        @click="showAllAnchors = true"
      >{{ copy.moreAnchors(hiddenAnchorCount) }}</GcBareButton>
    </div>
    <p v-if="expanded" class="review-node-explanation">{{ section.explanation }}</p>
  </GcCanvasNodeCard>
</template>

<style scoped>
.review-node-card {
  display: grid;
  gap: var(--gc-size-6);
  min-width: 0;
  border: var(--gc-size-1) solid var(--gc-review-node-border);
  border-radius: var(--gc-review-node-radius);
  background: var(--gc-review-node-bg);
  box-shadow: var(--gc-review-node-shadow);
  padding: var(--gc-size-8) var(--gc-size-10);
}
.review-node-card[data-review-mark='reviewed'] { border-color: var(--gc-ac); }
.review-node-card[data-review-mark='olderHead'] { opacity: var(--gc-review-visited-opacity); }
.review-node-card[data-review-node-expanded='true'] { background: var(--gc-review-node-bg-active); border-color: var(--gc-ac); }
.review-node-banner { display: flex; align-items: center; gap: var(--gc-size-6); min-width: 0; }
.review-node-dot { width: var(--gc-size-7); height: var(--gc-size-7); flex: none; border-radius: var(--gc-round); }
.review-node-dot[data-review-priority='primary'] { background: var(--gc-review-primary); }
.review-node-dot[data-review-priority='secondary'] { background: var(--gc-review-secondary); }
.review-node-dot[data-review-priority='skim'] { background: var(--gc-review-skim); }
.review-node-disclosure {
  display: grid;
  width: var(--gc-size-18);
  height: var(--gc-size-18);
  flex: none;
  place-items: center;
  border-radius: var(--gc-size-3);
  color: var(--gc-tx3);
  font-size: var(--gc-size-15);
  line-height: 1;
}
.review-node-disclosure:hover { background: var(--gc-elev2); color: var(--gc-tx); }
.review-node-title {
  display: -webkit-box;
  overflow: hidden;
  max-width: var(--gc-review-card-measure);
  min-width: 0;
  color: var(--gc-tx);
  font-size: var(--gc-size-13);
  font-weight: 600;
  hyphens: none;
  line-height: var(--gc-line-identity);
  overflow-wrap: break-word;
  word-break: normal;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: var(--gc-review-card-title-lines);
}
.review-node-meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-4); }
.review-node-preview {
  display: flex;
  flex-wrap: wrap;
  gap: var(--gc-size-4);
  border-radius: var(--gc-size-6);
  background: var(--gc-diff-surface);
  padding: var(--gc-size-5) var(--gc-size-6);
}
.review-node-anchor, .review-node-more {
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-3);
  background: var(--gc-elev);
  color: var(--gc-ac2);
  padding: var(--gc-size-2) var(--gc-size-6);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11_5);
  font-variant-numeric: tabular-nums;
  line-height: var(--gc-line-diff);
}
.review-node-more { color: var(--gc-tx3); }
.review-node-anchor:hover, .review-node-more:hover { border-color: var(--gc-ac); color: var(--gc-tx); }
.review-node-anchor[data-review-anchor-selected='true'] { outline: var(--gc-size-2) solid var(--gc-review-anchor-ring); outline-offset: calc(var(--gc-size-1) * -1); }
.review-node-explanation {
  max-width: var(--gc-review-card-measure);
  color: var(--gc-tx3);
  font-size: var(--gc-size-11_5);
  hyphens: none;
  line-height: var(--gc-line-description);
  overflow-wrap: break-word;
  word-break: normal;
}
.review-node-disclosure:focus-visible, .review-node-anchor:focus-visible, .review-node-more:focus-visible {
  outline: var(--gc-size-2) solid var(--gc-ac);
  outline-offset: var(--gc-size-1);
}
</style>
