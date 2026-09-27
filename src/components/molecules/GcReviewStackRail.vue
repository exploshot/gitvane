<script setup lang="ts">
import { computed } from 'vue'

import GcReviewKindBadge from '@/components/atoms/GcReviewKindBadge.vue'
import GcReviewPriorityBadge from '@/components/atoms/GcReviewPriorityBadge.vue'
import { REVIEW_ANALYSIS_COPY as copy, REVIEW_PRIORITY_ORDER } from '@/constants/reviewAnalysis'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import type { ReviewAnalysis, ReviewFile, ReviewNodeId, ReviewPriority, ReviewStack } from '@/types/generated/bindings'

interface StackRow {
  stack: ReviewStack
  ordinal: string
  priority: ReviewPriority
  fileCount: number
  changedLineCount: number | null
  reviewed: number
  total: number
}

const props = withDefaults(defineProps<{
  analysis: ReviewAnalysis
  selectedStackId: string | null
  selectedFileId?: string | null
  foldedSectionIds?: readonly string[]
}>(), { selectedFileId: null, foldedSectionIds: () => [] })

const marks = useReviewMarksStore()

const emit = defineEmits<{ select: [stack: ReviewStack | null]; selectFile: [file: ReviewFile] }>()

function stackProgress(stack: ReviewStack): { reviewed: number; total: number } {
  const nodes = props.analysis.files.filter(file => stack.fileIds.includes(file.id)).flatMap<ReviewNodeId>(file => {
    const sections = file.sectionTree?.sections ?? []
    return sections.length === 0
      ? [{ kind: 'file' as const, fileId: file.id }]
      : sections.map(section => ({ kind: 'section' as const, fileId: file.id, sectionId: section.id }))
  })
  return { reviewed: nodes.filter(node => marks.status(node) === 'reviewed').length, total: nodes.length }
}

const currentFiles = computed(() => {
  const stack = props.analysis.stacks.find(stack => stack.id === props.selectedStackId)
  if (stack === undefined) return []
  return stack.fileIds.map(id => {
    const file = props.analysis.files.find(file => file.id === id)
    if (file === undefined) throw new Error(`Missing stack file ${id}`)
    const sections = file.sectionTree?.sections ?? []
    const read = sections.length > 0
      ? sections.every(section => marks.status({ kind: 'section', fileId: id, sectionId: section.id }) === 'reviewed')
      : marks.status({ kind: 'file', fileId: id }) === 'reviewed'
    const folded = sections.filter(section => props.foldedSectionIds.includes(`section:${id}:${section.id}`)).length
    const ranges = sections.flatMap(section => section.changedLineRanges)
    function coveredLines(side: 'new' | 'old'): number {
      let end = 0
      let count = 0
      for (const range of ranges.filter(range => range.side === side).sort((left, right) => left.lineStart - right.lineStart)) {
        count += Math.max(0, range.lineEnd - Math.max(end, range.lineStart - 1))
        end = Math.max(end, range.lineEnd)
      }
      return count
    }
    return { file, read, folded, changes: file.lineCoverage.kind === 'complete' && sections.length > 0 ? REVIEW_DETAIL_PANE_COPY.fileChanges(coveredLines('new'), coveredLines('old')) : null }
  })
})

const rows = computed<readonly StackRow[]>(() => {
  const filesById = new Map(props.analysis.files.map((file) => [file.id, file]))
  return props.analysis.stacks.map((stack, index) => {
    let priorityRank = REVIEW_PRIORITY_ORDER.length - 1
    let changedLineCount: number | null = 0
    let fileCount = 0
    for (const fileId of stack.fileIds) {
      const file = filesById.get(fileId)
      if (file === undefined) throw new Error(`Missing stack file ${fileId}`)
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
    const priority = REVIEW_PRIORITY_ORDER[priorityRank]
    if (priority === undefined) throw new RangeError(String(priorityRank))
    return {
      stack,
      ordinal: copy.stackOrdinal(index),
      priority,
      fileCount,
      changedLineCount,
      ...stackProgress(stack),
    }
  })
})
</script>

<template>
  <div class="review-stack-rail" role="group" :aria-label="copy.stackRail">
    <p v-if="marks.error" role="alert">{{ marks.error }}</p>
    <button
      v-for="row in rows"
      :key="row.stack.id"
      type="button"
      class="review-stack-row"
      :class="{ 'review-stack-row--unrelated': row.stack.cohesion.kind === 'unrelated' }"
      :data-review-stack="row.stack.id"
      :data-review-priority="row.priority"
      :aria-current="row.stack.id === selectedStackId ? 'true' : undefined"
      :aria-label="copy.selectStack(row.stack.title)"
      :title="row.stack.explanation"
      @click="emit('select', row.stack)"
    >
      <span class="review-stack-bar" aria-hidden="true" />
      <span class="review-stack-copy">
        <span class="review-stack-title">
          <span class="review-stack-ordinal" aria-hidden="true">{{ row.ordinal }}</span>{{ row.stack.title }}
        </span>
        <span v-if="row.stack.id === selectedStackId" class="review-stack-explanation">{{ row.stack.explanation }}</span>
        <span class="review-stack-meta">
          <GcReviewPriorityBadge :priority="row.priority" />
          <span class="review-stack-counts">{{ copy.stackCounts(row.fileCount, row.changedLineCount) }}</span>
          <span class="review-stack-counts" data-review-progress>{{ REVIEW_DETAIL_PANE_COPY.reviewProgress(row.reviewed, row.total) }}</span>
        </span>
        <progress :value="row.reviewed" :max="Math.max(1, row.total)" :aria-label="REVIEW_DETAIL_PANE_COPY.reviewProgress(row.reviewed, row.total)" />
      </span>
    </button>
    <button
      type="button"
      class="review-stack-row review-stack-row--all"
      data-review-stack="all"
      :aria-current="selectedStackId === null ? 'true' : undefined"
      :aria-label="copy.clearStack"
      :title="copy.allStacksTitle"
      @click="emit('select', null)"
    >
      <span class="review-stack-bar" aria-hidden="true" />
      <span class="review-stack-copy">
        <span class="review-stack-title">{{ copy.clearStack }}</span>
      </span>
    </button>
    <section v-if="currentFiles.length" class="review-stack-files">
      <h3>{{ REVIEW_DETAIL_PANE_COPY.files }}</h3>
      <button v-for="row in currentFiles" :key="row.file.id" type="button" class="review-stack-file" :data-review-file="row.file.id" :data-reviewed="row.read" :aria-current="row.file.id === selectedFileId ? 'true' : undefined" @click="emit('selectFile', row.file)">
        <span class="review-stack-file-path">{{ row.file.path }}</span>
        <span class="review-stack-meta"><GcReviewPriorityBadge :priority="row.file.reviewPriority" /><GcReviewKindBadge :kind="row.file.changeKind" /></span>
        <span class="review-stack-meta"><span v-if="row.changes">{{ row.changes }}</span><span v-if="row.folded">{{ REVIEW_DETAIL_PANE_COPY.folded(row.folded) }}</span><span v-if="row.read">{{ REVIEW_DETAIL_PANE_COPY.reviewProgress(1, 1) }}</span></span>
      </button>
    </section>
  </div>
</template>

<style scoped>
.review-stack-rail { display: grid; align-content: start; }
.review-stack-row--unrelated { opacity: 0.6; }
progress { width: 100%; height: var(--gc-size-2); accent-color: var(--gc-ac); }
.review-stack-files { padding: var(--gc-size-12); border-top: var(--gc-size-1) solid var(--gc-bd); }
.review-stack-files h3 { color: var(--gc-tx3); font-size: var(--gc-size-11); margin-bottom: var(--gc-size-8); }
.review-stack-file { display: grid; width: 100%; gap: var(--gc-size-4); padding: var(--gc-size-8); text-align: left; font-size: var(--gc-size-11); color: var(--gc-tx3); }
.review-stack-file[aria-current=true] { background: var(--gc-acbg); }
.review-stack-file-path { color: var(--gc-tx); font-family: var(--gc-font-mono); overflow-wrap: anywhere; }
.review-stack-row {
  display: grid;
  align-items: center;
  gap: var(--gc-size-8);
  grid-template-columns: var(--gc-size-2) minmax(0, 1fr);
  width: 100%;
  min-width: var(--gc-review-stack-row-min-width);
  border-bottom: var(--gc-size-1) solid var(--gc-bd2);
  padding: var(--gc-size-8) var(--gc-size-10) var(--gc-size-8) 0;
  text-align: left;
}
.review-stack-row:hover { background: var(--gc-elev); }
.review-stack-row:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(var(--gc-size-1) * -1); }
.review-stack-row[aria-current='true'] { background: var(--gc-acbg); }
.review-stack-bar { align-self: stretch; width: var(--gc-size-2); border-radius: var(--gc-size-2); }
.review-stack-row[data-review-priority='primary'] .review-stack-bar { background: var(--gc-review-primary); }
.review-stack-row[data-review-priority='secondary'] .review-stack-bar { background: var(--gc-review-secondary); }
.review-stack-row[data-review-priority='skim'] .review-stack-bar { background: var(--gc-review-skim); }
.review-stack-row[aria-current='true'] .review-stack-bar { background: var(--gc-ac); }
.review-stack-row--all { border-bottom-style: dashed; }
.review-stack-row--all .review-stack-bar { background: transparent; }
.review-stack-row--all .review-stack-title { color: var(--gc-tx3); font-weight: 500; }
.review-stack-ordinal { margin-right: var(--gc-size-4); color: var(--gc-tx3); font-family: var(--gc-font-mono); font-size: var(--gc-size-11); font-variant-numeric: tabular-nums; }
.review-stack-copy { display: grid; min-width: 0; gap: var(--gc-size-2); }
.review-stack-title {
  display: -webkit-box;
  overflow: hidden;
  color: var(--gc-tx);
  overflow-wrap: break-word;
  font-size: var(--gc-size-13);
  font-weight: 600;
  line-height: var(--gc-line-identity);
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}
.review-stack-explanation {
  display: -webkit-box;
  overflow: hidden;
  color: var(--gc-tx3);
  font-size: var(--gc-size-11_5);
  line-height: var(--gc-line-identity);
  overflow-wrap: break-word;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}
.review-stack-meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-6); }
.review-stack-counts { color: var(--gc-tx3); font-size: var(--gc-size-10_5); white-space: nowrap; }
</style>
