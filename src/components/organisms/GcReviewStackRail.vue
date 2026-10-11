<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, ref, watch } from 'vue'

import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { REVIEW_ANALYSIS_COPY as copy, REVIEW_CONSTELLATION_COPY as routeCopy, REVIEW_PRIORITY_ORDER, REVIEW_STACK_FILE_LIST_MAX_HEIGHT_PX, REVIEW_STACK_FILE_ROW_HEIGHT_PX, REVIEW_STACK_FILE_WINDOW_OVERSCAN, REVIEW_STACK_FILE_WINDOW_THRESHOLD, REVIEW_STACK_RAIL_MAX_HEIGHT_PX, REVIEW_STACK_ROW_HEIGHT_PX, REVIEW_STACK_WINDOW_OVERSCAN, REVIEW_STACK_WINDOW_THRESHOLD, REVIEW_CHANGE_KIND_GROUPS, REVIEW_CHANGE_KIND_LABELS, REVIEW_KIND_TONES, REVIEW_PRIORITY_LABELS, REVIEW_PRIORITY_TONES } from '@/constants/reviewAnalysis'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import type { ReviewPageRecovery } from '@/stores/reviewAnalysis'
import type { ReviewAnalysis, ReviewAnalysisManifest, ReviewFile, ReviewNodeId, ReviewPriority, ReviewStack } from '@/types/generated/bindings'

interface StackRow {
  stack: ReviewStack | null
  summary: { id: string; title: string; fileCount: number } | null
  pending: boolean
  id: string
  index: number
  ordinal: string
  priority: ReviewPriority
  fileCount: number
  changedLineCount: number | null
  reviewed: number
  total: number
}

const props = withDefaults(defineProps<{
  analysis: ReviewAnalysis
  manifest?: ReviewAnalysisManifest | null
  pageErrors?: Readonly<Record<number, string>>
  pageLoading?: Readonly<Record<number, boolean>>
  pageRecoveries?: Readonly<Record<number, ReviewPageRecovery>>
  selectedStackId: string | null
  selectedFileId?: string | null
  foldedSectionIds?: readonly string[]
}>(), { selectedFileId: null, foldedSectionIds: () => [], manifest: null, pageErrors: () => ({}), pageLoading: () => ({}), pageRecoveries: () => ({}) })

const marks = useReviewMarksStore()

const emit = defineEmits<{ select: [stack: ReviewStack | null]; selectFile: [file: ReviewFile]; requestOrdinal: [ordinal: number] }>()
const scrollTop = ref(0)
const rail = ref<HTMLElement | null>(null)
const viewportHeight = ref(600)
const filesScrollTop = ref(0)
const filesViewportHeight = ref(REVIEW_STACK_FILE_LIST_MAX_HEIGHT_PX)
function onScroll(event: Event): void {
  if (!(event.target instanceof HTMLElement)) return
  scrollTop.value = event.target.scrollTop
  viewportHeight.value = event.target.clientHeight
}
function onFilesScroll(event: Event): void {
  if (!(event.target instanceof HTMLElement)) return
  filesScrollTop.value = event.target.scrollTop
  filesViewportHeight.value = event.target.clientHeight
}

function stackProgress(stack: ReviewStack): { reviewed: number; total: number } {
  const stackFileIds = new Set(stack.fileIds)
  const nodes = props.analysis.files.filter(file => stackFileIds.has(file.id)).flatMap<ReviewNodeId>(file => {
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
  const filesById = new Map(props.analysis.files.map(file => [file.id, file]))
  const foldedIds = new Set(props.foldedSectionIds)
  return stack.fileIds.map(id => {
    const file = filesById.get(id)
    if (file === undefined) throw new Error(`Missing stack file ${id}`)
    const sections = file.sectionTree?.sections ?? []
    const read = sections.length > 0
      ? sections.every(section => marks.status({ kind: 'section', fileId: id, sectionId: section.id }) === 'reviewed')
      : marks.status({ kind: 'file', fileId: id }) === 'reviewed'
    const folded = sections.filter(section => foldedIds.has(`section:${id}:${section.id}`)).length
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
const fileWindowStart = computed(() => currentFiles.value.length <= REVIEW_STACK_FILE_WINDOW_THRESHOLD ? 0
  : Math.max(0, Math.floor(filesScrollTop.value / REVIEW_STACK_FILE_ROW_HEIGHT_PX) - REVIEW_STACK_FILE_WINDOW_OVERSCAN))
const fileWindowEnd = computed(() => currentFiles.value.length <= REVIEW_STACK_FILE_WINDOW_THRESHOLD ? currentFiles.value.length
  : Math.min(currentFiles.value.length, Math.ceil((filesScrollTop.value + filesViewportHeight.value) / REVIEW_STACK_FILE_ROW_HEIGHT_PX) + REVIEW_STACK_FILE_WINDOW_OVERSCAN))
const visibleFiles = computed(() => currentFiles.value.slice(fileWindowStart.value, fileWindowEnd.value))

const rows = computed<readonly StackRow[]>(() => {
  const filesById = new Map(props.analysis.files.map((file) => [file.id, file]))
  const stacksById = new Map(props.analysis.stacks.map(stack => [stack.id, stack]))
  const pendingIds = new Set(props.manifest?.pendingStackIds ?? [])
  const summaries = (props.manifest as ReviewAnalysisManifest & { stackSummaries?: ReadonlyArray<{ id: string; title: string; fileCount: number }> } | null)?.stackSummaries ?? []
  return (props.manifest?.stackIds ?? props.analysis.stacks.map(stack => stack.id)).map((id, index) => {
    const stack = stacksById.get(id)
    const summary = summaries[index] ?? null
    const pending = pendingIds.has(id)
    if (stack === undefined) return { stack: null, summary, pending, id, index, ordinal: copy.stackOrdinal(index), priority: 'skim' as ReviewPriority, fileCount: summary?.fileCount ?? 0,
      changedLineCount: null, reviewed: 0, total: 0 }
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
      summary,
      pending,
      id,
      index,
      ordinal: copy.stackOrdinal(index),
      priority,
      fileCount,
      changedLineCount,
      ...stackProgress(stack),
    }
  })
})
const windowStart = computed(() => rows.value.length <= REVIEW_STACK_WINDOW_THRESHOLD ? 0
  : Math.max(0, Math.floor(scrollTop.value / REVIEW_STACK_ROW_HEIGHT_PX) - REVIEW_STACK_WINDOW_OVERSCAN))
const windowEnd = computed(() => rows.value.length <= REVIEW_STACK_WINDOW_THRESHOLD ? rows.value.length
  : Math.min(rows.value.length, Math.ceil((scrollTop.value + viewportHeight.value) / REVIEW_STACK_ROW_HEIGHT_PX) + REVIEW_STACK_WINDOW_OVERSCAN))
const visibleRows = computed(() => rows.value.slice(windowStart.value, windowEnd.value))
watch(() => props.selectedStackId, (id) => {
  if (id === null || rows.value.length <= REVIEW_STACK_WINDOW_THRESHOLD || rail.value === null) return
  const index = rows.value.findIndex(row => row.id === id)
  if (index < 0) return
  const top = index * REVIEW_STACK_ROW_HEIGHT_PX
  if (top < rail.value.scrollTop || top + REVIEW_STACK_ROW_HEIGHT_PX > rail.value.scrollTop + rail.value.clientHeight) {
    rail.value.scrollTop = top
  }
})
</script>

<template>
  <div ref="rail" class="review-stack-rail" role="group" :aria-label="copy.stackRail" :style="{ maxHeight: `${REVIEW_STACK_RAIL_MAX_HEIGHT_PX}px` }" @scroll="onScroll">
    <div v-if="windowStart" :style="{ height: `${windowStart * REVIEW_STACK_ROW_HEIGHT_PX}px` }" aria-hidden="true" />
    <GcButton unstyled
      v-for="row in visibleRows"
      :key="row.id"
      type="button"
      class="review-stack-row"
      :class="{ 'review-stack-row--unrelated': row.stack?.cohesion.kind === 'unrelated' }"
      :data-review-stack="row.id"
      :data-review-priority="row.priority"
      :aria-current="row.id === selectedStackId ? 'true' : undefined"
      :aria-label="row.stack ? copy.selectStack(row.stack.title) : row.pending || pageLoading[row.index] ? row.summary?.title ?? row.id : pageRecoveries[row.index] === 'reanalyze' || pageErrors[row.index] ? routeCopy.pageRetry : routeCopy.pageLoad"
      :aria-busy="row.stack === null && (row.pending || pageLoading[row.index])"
      :disabled="row.stack === null && (row.pending || pageRecoveries[row.index] === 'reanalyze')"
      :title="row.stack ? `${row.stack.title}\n${row.stack.explanation}` : row.summary?.title ?? row.id"
      :style="{ height: `${REVIEW_STACK_ROW_HEIGHT_PX}px` }"
      @click="row.stack ? emit('select', row.stack) : emit('requestOrdinal', row.index)"
    >
      <span class="review-stack-bar" aria-hidden="true" />
      <span class="review-stack-copy">
        <span class="review-stack-title" :title="row.stack?.title ?? row.summary?.title ?? row.id">
          <span class="review-stack-ordinal" aria-hidden="true">{{ row.ordinal }}</span>{{ row.stack?.title ?? row.summary?.title ?? row.id }}
        </span>
        <span v-if="row.stack && row.id === selectedStackId" class="review-stack-explanation" :title="row.stack.explanation">{{ row.stack.explanation }}</span>
        <span v-if="row.stack === null && !row.pending && !pageLoading[row.index]" class="review-stack-counts" :title="routeCopy.pageLoad">{{ routeCopy.pageLoad }}</span>
        <span v-if="row.stack" class="review-stack-meta">
          <GcStatusPill :tone="REVIEW_PRIORITY_TONES[row.priority]" :label="REVIEW_PRIORITY_LABELS[row.priority]" :data-review-priority="row.priority" />
          <span class="review-stack-counts" :title="copy.stackCounts(row.fileCount, row.changedLineCount)">{{ copy.stackCounts(row.fileCount, row.changedLineCount) }}</span>
          <span class="review-stack-counts" data-review-progress :title="REVIEW_DETAIL_PANE_COPY.reviewProgress(row.reviewed, row.total)">{{ REVIEW_DETAIL_PANE_COPY.reviewProgress(row.reviewed, row.total) }}</span>
        </span>
        <progress v-if="row.stack" :value="row.reviewed" :max="Math.max(1, row.total)" :aria-label="REVIEW_DETAIL_PANE_COPY.reviewProgress(row.reviewed, row.total)" :title="REVIEW_DETAIL_PANE_COPY.reviewProgress(row.reviewed, row.total)" />
      </span>
    </GcButton>
    <div v-if="windowEnd < rows.length" :style="{ height: `${(rows.length - windowEnd) * REVIEW_STACK_ROW_HEIGHT_PX}px` }" aria-hidden="true" />
    <GcButton unstyled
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
    </GcButton>
    <section v-if="currentFiles.length" class="review-stack-files" :style="{ maxHeight: `${REVIEW_STACK_FILE_LIST_MAX_HEIGHT_PX}px` }" @scroll="onFilesScroll">
      <GcSectionHeader variant="eyebrow" as="h3" :title="REVIEW_DETAIL_PANE_COPY.files" class="mb-gc-8" />
      <div v-if="fileWindowStart" :style="{ height: `${fileWindowStart * REVIEW_STACK_FILE_ROW_HEIGHT_PX}px` }" aria-hidden="true" />
      <GcButton unstyled v-for="row in visibleFiles" :key="row.file.id" type="button" class="review-stack-file" :data-review-file="row.file.id" :data-reviewed="row.read" :aria-current="row.file.id === selectedFileId ? 'true' : undefined" :style="{ height: `${REVIEW_STACK_FILE_ROW_HEIGHT_PX}px` }" :title="row.file.path" @click="emit('selectFile', row.file)">
        <span class="review-stack-file-path">{{ row.file.path }}</span>
        <span class="review-stack-meta"><GcStatusPill :tone="REVIEW_PRIORITY_TONES[row.file.reviewPriority]" :label="REVIEW_PRIORITY_LABELS[row.file.reviewPriority]" :data-review-priority="row.file.reviewPriority" /><GcStatusPill :tone="REVIEW_KIND_TONES[REVIEW_CHANGE_KIND_GROUPS[row.file.changeKind]]" :label="REVIEW_CHANGE_KIND_LABELS[row.file.changeKind]" :data-review-kind="row.file.changeKind" :data-review-kind-group="REVIEW_CHANGE_KIND_GROUPS[row.file.changeKind]" /></span>
        <span class="review-stack-meta"><span v-if="row.changes">{{ row.changes }}</span><span v-if="row.folded">{{ REVIEW_DETAIL_PANE_COPY.folded(row.folded) }}</span><span v-if="row.read">{{ REVIEW_DETAIL_PANE_COPY.reviewProgress(1, 1) }}</span></span>
      </GcButton>
      <div v-if="fileWindowEnd < currentFiles.length" :style="{ height: `${(currentFiles.length - fileWindowEnd) * REVIEW_STACK_FILE_ROW_HEIGHT_PX}px` }" aria-hidden="true" />
    </section>
  </div>
</template>

<style scoped>
.review-stack-rail { display: grid; align-content: start; overflow-y: auto; min-height: 0; }
.review-stack-rail > .review-stack-row:not(.review-stack-row--all) { box-sizing: border-box; overflow: hidden; }
.review-stack-row--unrelated { opacity: 0.6; }
progress { width: 100%; height: var(--gc-size-2); accent-color: var(--gc-ac); }
.review-stack-files { padding: var(--gc-size-12); border-top: var(--gc-size-1) solid var(--gc-bd); overflow-y: auto; }
.review-stack-file { display: grid; box-sizing: border-box; width: 100%; min-width: 0; gap: var(--gc-size-4); overflow: hidden; padding: var(--gc-size-8); text-align: left; font-size: var(--gc-size-11); color: var(--gc-tx3); }
.review-stack-file[aria-current=true] { background: var(--gc-acbg); }
.review-stack-file-path { min-width: 0; overflow: hidden; color: var(--gc-tx); font-family: var(--gc-font-mono); text-overflow: ellipsis; white-space: nowrap; }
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
.review-stack-copy { display: grid; min-width: 0; min-height: 0; overflow: hidden; gap: var(--gc-size-2); }
.review-stack-title {
  display: block;
  min-width: 0;
  overflow: hidden;
  color: var(--gc-tx);
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--gc-size-13);
  font-weight: 600;
  line-height: var(--gc-line-identity);
}
.review-stack-explanation {
  display: block;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--gc-tx3);
  font-size: var(--gc-size-11_5);
  line-height: var(--gc-line-identity);
}
.review-stack-meta { display: flex; min-width: 0; overflow: hidden; flex-wrap: nowrap; align-items: center; gap: var(--gc-size-6); white-space: nowrap; }
.review-stack-counts { min-width: 0; overflow: hidden; color: var(--gc-tx3); font-size: var(--gc-size-10_5); text-overflow: ellipsis; white-space: nowrap; }
.review-stack-copy progress { min-height: 0; max-height: var(--gc-size-2); }
</style>
