<script setup lang="ts">
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_CHANGE_KIND_GROUPS,
  REVIEW_CHANGE_KIND_LABELS,
  REVIEW_DISCLOSURE_ICONS,
  REVIEW_KIND_TONES,
  REVIEW_PRIORITY_LABELS,
  REVIEW_PRIORITY_TONES,
  REVIEW_STACK_PATH_SEPARATOR,
} from '@/constants/reviewAnalysis'
import type { FileHotspot, ReviewFile, ReviewNodeId } from '@/types/generated/bindings'

const props = defineProps<{ file: ReviewFile; hotspot?: FileHotspot; expanded: boolean }>()
const emit = defineEmits<{ toggle: [] }>()
const marks = useReviewMarksStore()
const fileNode = computed<ReviewNodeId>(() => ({ kind: 'file', fileId: props.file.id }))
const markStatus = computed(() => marks.status(fileNode.value))
const markLabel = computed(() => markStatus.value === 'reviewed' ? REVIEW_DETAIL_PANE_COPY.unmarkReviewed : REVIEW_DETAIL_PANE_COPY.markReviewed)
const markTitle = computed(() => markStatus.value === 'olderHead' ? REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead
  : markStatus.value === 'changed' ? REVIEW_DETAIL_PANE_COPY.changedSinceReview : markLabel.value)
const separatorIndex = computed(() => props.file.path.lastIndexOf(REVIEW_STACK_PATH_SEPARATOR))
const directory = computed(() => props.file.path.slice(0, separatorIndex.value))
const basename = computed(() => props.file.path.slice(separatorIndex.value + 1))
const pathTitle = computed(() => props.file.previousPath === null ? props.file.path
  : `${props.file.path}\n${REVIEW_ANALYSIS_COPY.renamedFrom(props.file.previousPath)}`)
const changes = computed(() => {
  if (props.file.lineCoverage.kind !== 'complete') return null
  const ranges = (props.file.sectionTree?.sections ?? []).flatMap(section => section.changedLineRanges)
  function coveredLines(side: 'new' | 'old'): number {
    let end = 0
    let count = 0
    for (const range of ranges.filter(range => range.side === side).sort((left, right) => left.lineStart - right.lineStart)) {
      count += Math.max(0, range.lineEnd - Math.max(end, range.lineStart - 1))
      end = Math.max(end, range.lineEnd)
    }
    return count
  }
  return REVIEW_DETAIL_PANE_COPY.fileChanges(coveredLines('new'), coveredLines('old'))
})
</script>

<template>
  <header class="review-plan-file-row">
    <GcButton size="tinyIcon" variant="muted" type="button" class="review-plan-file-disclosure"
      :aria-expanded="expanded" :aria-label="REVIEW_ANALYSIS_COPY.toggleFile(file.path, expanded)"
      @click="emit('toggle')">
      <GcIcon :name="expanded ? REVIEW_DISCLOSURE_ICONS.expanded : REVIEW_DISCLOSURE_ICONS.collapsed" size="branch" />
    </GcButton>
    <span class="review-plan-file-path" :title="pathTitle">
      <span v-if="separatorIndex >= 0" class="review-plan-file-directory">{{ directory }}{{ REVIEW_STACK_PATH_SEPARATOR }}</span><strong class="review-plan-file-basename">{{ basename }}</strong>
    </span>
    <GcCheckbox class="review-plan-file-checkbox" :model-value="markStatus === 'reviewed'"
      :disabled="marks.pending || marks.scope === null" :label="markLabel" :title="markTitle"
      @update:model-value="marks.toggle(fileNode)" />
    <span class="review-plan-file-meta">
      <span v-if="hotspot" class="review-analysis-hotspot" :title="REVIEW_ANALYSIS_COPY.hotspotDetail(hotspot)">{{ REVIEW_ANALYSIS_COPY.hotspotBadge(hotspot) }}</span>
      <GcStatusPill :tone="REVIEW_KIND_TONES[REVIEW_CHANGE_KIND_GROUPS[file.changeKind]]" :label="REVIEW_CHANGE_KIND_LABELS[file.changeKind]" :data-review-kind="file.changeKind" :data-review-kind-group="REVIEW_CHANGE_KIND_GROUPS[file.changeKind]" />
      <GcStatusPill :tone="REVIEW_PRIORITY_TONES[file.reviewPriority]" :label="REVIEW_PRIORITY_LABELS[file.reviewPriority]" :data-review-priority="file.reviewPriority" />
      <span v-if="changes !== null" class="review-plan-file-changes">{{ changes }}</span>
    </span>
  </header>
</template>

<style scoped>
.review-plan-file-row { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; column-gap: var(--gc-size-6); row-gap: var(--gc-size-4); min-width: 0; padding: var(--gc-size-7) var(--gc-size-8); background: var(--gc-panel); }
.review-plan-file-disclosure { grid-column: 1; grid-row: 1; }
.review-plan-file-path { display: flex; grid-column: 2; grid-row: 1; min-width: 0; overflow: hidden; color: var(--gc-tx); font-family: var(--gc-font-mono); font-size: var(--gc-size-11_5); white-space: nowrap; }
.review-plan-file-directory { min-width: 0; overflow: hidden; flex: 0 1 auto; color: var(--gc-tx3); direction: rtl; text-align: left; text-overflow: ellipsis; }
.review-plan-file-basename { max-width: 100%; overflow: hidden; flex: none; text-overflow: ellipsis; }
.review-plan-file-checkbox { grid-column: 3; grid-row: 1; margin: 0; accent-color: var(--gc-ac); }
.review-plan-file-meta { display: flex; grid-column: 2 / 4; grid-row: 2; min-width: 0; flex-wrap: wrap; align-items: center; gap: var(--gc-size-4); color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
.review-plan-file-changes { font-variant-numeric: tabular-nums; white-space: nowrap; }
</style>
