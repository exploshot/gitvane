<script setup lang="ts">
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import { computed, onScopeDispose, ref, watch } from 'vue'

import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { REVIEW_ANALYSIS_COPY as copy, REVIEW_CONSTELLATION_COPY as routeCopy, REVIEW_PRIORITY_ORDER, REVIEW_STACK_FILE_LIST_MAX_HEIGHT_PX, REVIEW_STACK_FILE_ROW_HEIGHT_PX, REVIEW_STACK_FILE_WINDOW_OVERSCAN, REVIEW_STACK_FILE_WINDOW_THRESHOLD, REVIEW_STACK_LIST_MAX_HEIGHT_PX, REVIEW_STACK_PATH_SEPARATOR, REVIEW_STACK_ROW_HEIGHT_PX, REVIEW_STACK_WINDOW_OVERSCAN, REVIEW_STACK_WINDOW_THRESHOLD, REVIEW_VIRTUAL_LIST_MAX_VIEWPORT_HEIGHT, REVIEW_CHANGE_KIND_GROUPS, REVIEW_CHANGE_KIND_LABELS, REVIEW_KIND_TONES, REVIEW_PRIORITY_LABELS, REVIEW_PRIORITY_TONES } from '@/constants/reviewAnalysis'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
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
  pageWaiting?: Readonly<Record<number, boolean>>
  pageLoading?: Readonly<Record<number, boolean>>
  pageRecoveries?: Readonly<Record<number, ReviewPageRecovery>>
  selectedStackId: string | null
  showFiles?: boolean
  selectedFileId?: string | null
  foldedSectionIds?: readonly string[]
}>(), { showFiles: true, selectedFileId: null, foldedSectionIds: () => [], manifest: null, pageErrors: () => ({}), pageWaiting: () => ({}), pageLoading: () => ({}), pageRecoveries: () => ({}) })

const marks = useReviewMarksStore()
const backgroundTasks = useBackgroundTasksStore()

const emit = defineEmits<{ select: [stack: ReviewStack]; selectFile: [file: ReviewFile]; requestOrdinal: [ordinal: number] }>()
const scrollTop = ref(0)
const rail = ref<HTMLElement | null>(null)
const viewportHeight = ref(REVIEW_STACK_LIST_MAX_HEIGHT_PX)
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
    const separatorIndex = file.path.lastIndexOf(REVIEW_STACK_PATH_SEPARATOR)
    return { file, read, folded,
      directory: separatorIndex < 0 ? '' : file.path.slice(0, separatorIndex),
      hasDirectory: separatorIndex >= 0,
      basename: file.path.slice(separatorIndex + 1),
      changes: file.lineCoverage.kind === 'complete' && sections.length > 0 ? REVIEW_DETAIL_PANE_COPY.fileChanges(coveredLines('new'), coveredLines('old')) : null }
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
const reviewTasks = new Map<string, BackgroundTaskId>()
watch(rows, currentRows => {
  const activeKeys = new Set<string>()
  for (const row of currentRows) {
    if (row.stack === null || row.total === 0 || row.reviewed >= row.total) continue
    const identityKey = JSON.stringify([props.analysis.scope.providerKind, props.analysis.scope.providerAccountId,
      props.analysis.scope.providerRepositoryId, props.analysis.scope.pullRequestId,
      props.analysis.scope.headOid, row.id])
    activeKeys.add(identityKey)
    const id = reviewTasks.get(identityKey) ?? backgroundTasks.begin({
      phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'component-progress',
      subject: REVIEW_DETAIL_PANE_COPY.reviewingStack(row.stack.title), identityKey,
    })
    reviewTasks.set(identityKey, id)
    backgroundTasks.report(id, row.reviewed, row.total)
  }
  for (const [identityKey, id] of reviewTasks) {
    if (activeKeys.has(identityKey)) continue
    backgroundTasks.settle(id)
    reviewTasks.delete(identityKey)
  }
}, { immediate: true, flush: 'sync' })
onScopeDispose(() => {
  for (const id of reviewTasks.values()) backgroundTasks.abandon(id)
  reviewTasks.clear()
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
  <div class="review-stack-rail" role="group" :aria-label="copy.stackRail">
    <div ref="rail" class="review-stack-list" :class="{ 'review-stack-list--virtual': rows.length > REVIEW_STACK_WINDOW_THRESHOLD }"
      :style="rows.length > REVIEW_STACK_WINDOW_THRESHOLD ? { maxHeight: `min(${REVIEW_STACK_LIST_MAX_HEIGHT_PX}px, ${REVIEW_VIRTUAL_LIST_MAX_VIEWPORT_HEIGHT})` } : undefined" @scroll="onScroll">
      <div v-if="windowStart" :style="{ height: `${windowStart * REVIEW_STACK_ROW_HEIGHT_PX}px` }" aria-hidden="true" />
      <GcListRow :full-title="row.stack ? `${row.stack.title}\n${row.stack.explanation}` : row.summary?.title ?? row.id"
        v-for="row in visibleRows"
        :key="row.id"
        class="review-stack-row"
        :class="{ 'review-stack-row--unrelated': row.stack?.cohesion.kind === 'unrelated' }"
        :data-review-stack="row.id"
        :data-review-priority="row.priority"
        :selected="row.id === selectedStackId"
        :aria-label="row.stack ? copy.selectStack(row.stack.title) : row.pending || pageLoading[row.index] || pageWaiting[row.index] || pageErrors[row.index] !== undefined ? row.summary?.title ?? row.id : routeCopy.pageLoad"
        :aria-busy="row.stack === null && (row.pending || pageLoading[row.index])"
        :disabled="row.stack === null && (row.pending || pageWaiting[row.index] === true || pageErrors[row.index] !== undefined || pageRecoveries[row.index] === 'reanalyze')"
        :style="{ height: `${REVIEW_STACK_ROW_HEIGHT_PX}px` }"
        @click="row.stack ? emit('select', row.stack) : pageErrors[row.index] === undefined && emit('requestOrdinal', row.index)"
      >
        <span class="review-stack-bar h-gc-32 shrink-0" aria-hidden="true" />
        <span class="review-stack-copy flex-1">
          <span class="review-stack-title">
            <span class="review-stack-ordinal" aria-hidden="true">{{ row.ordinal }}</span>{{ row.stack?.title ?? row.summary?.title ?? row.id }}
          </span>
          <span v-if="row.stack && row.id === selectedStackId" class="review-stack-explanation">{{ row.stack.explanation }}</span>
          <span v-if="row.stack === null && !row.pending && !pageLoading[row.index] && !pageWaiting[row.index] && pageErrors[row.index] === undefined" class="review-stack-counts" :title="routeCopy.pageLoad">{{ routeCopy.pageLoad }}</span>
          <span v-if="row.stack" class="review-stack-meta">
            <GcStatusPill :tone="REVIEW_PRIORITY_TONES[row.priority]" :label="REVIEW_PRIORITY_LABELS[row.priority]" :data-review-priority="row.priority" />
            <GcCountBadge :title="copy.stackCounts(row.fileCount, row.changedLineCount)" :count="copy.stackCounts(row.fileCount, row.changedLineCount)" />
            <GcCountBadge data-review-progress :title="REVIEW_DETAIL_PANE_COPY.reviewProgress(row.reviewed, row.total)" :count="REVIEW_DETAIL_PANE_COPY.reviewProgress(row.reviewed, row.total)" />
          </span>
        </span>
      </GcListRow>
      <div v-if="windowEnd < rows.length" :style="{ height: `${(rows.length - windowEnd) * REVIEW_STACK_ROW_HEIGHT_PX}px` }" aria-hidden="true" />
    </div>
    <section v-if="showFiles && currentFiles.length" class="review-stack-files"
      :class="{ 'review-stack-files--virtual': currentFiles.length > REVIEW_STACK_FILE_WINDOW_THRESHOLD }"
      :style="currentFiles.length > REVIEW_STACK_FILE_WINDOW_THRESHOLD ? { maxHeight: `min(${REVIEW_STACK_FILE_LIST_MAX_HEIGHT_PX}px, ${REVIEW_VIRTUAL_LIST_MAX_VIEWPORT_HEIGHT})` } : undefined" @scroll="onFilesScroll">
      <GcSectionHeader variant="eyebrow" as="h3" :title="REVIEW_DETAIL_PANE_COPY.files" class="mb-gc-8" />
      <div v-if="fileWindowStart" :style="{ height: `${fileWindowStart * REVIEW_STACK_FILE_ROW_HEIGHT_PX}px` }" aria-hidden="true" />
      <GcListRow :full-title="row.file.path" v-for="row in visibleFiles" :key="row.file.id" density="compact" :data-review-file="row.file.id" :data-reviewed="row.read" :selected="row.file.id === selectedFileId" :style="{ height: `${REVIEW_STACK_FILE_ROW_HEIGHT_PX}px` }" @click="emit('selectFile', row.file)">
        <span class="review-stack-file-copy flex-1"><span class="review-stack-file-path"><span v-if="row.hasDirectory" class="review-stack-file-directory">{{ row.directory }}</span><span v-if="row.hasDirectory" class="review-stack-file-separator">{{ REVIEW_STACK_PATH_SEPARATOR }}</span><strong class="review-stack-file-basename">{{ row.basename }}</strong></span><span class="review-stack-file-meta"><GcStatusPill :tone="REVIEW_PRIORITY_TONES[row.file.reviewPriority]" :label="REVIEW_PRIORITY_LABELS[row.file.reviewPriority]" :data-review-priority="row.file.reviewPriority" /><GcStatusPill :tone="REVIEW_KIND_TONES[REVIEW_CHANGE_KIND_GROUPS[row.file.changeKind]]" :label="REVIEW_CHANGE_KIND_LABELS[row.file.changeKind]" :data-review-kind="row.file.changeKind" :data-review-kind-group="REVIEW_CHANGE_KIND_GROUPS[row.file.changeKind]" /><span v-if="row.changes">{{ row.changes }}</span><span v-if="row.folded">{{ REVIEW_DETAIL_PANE_COPY.folded(row.folded) }}</span><span v-if="row.read">{{ REVIEW_DETAIL_PANE_COPY.reviewProgress(1, 1) }}</span></span></span>
      </GcListRow>
      <div v-if="fileWindowEnd < currentFiles.length" :style="{ height: `${(currentFiles.length - fileWindowEnd) * REVIEW_STACK_FILE_ROW_HEIGHT_PX}px` }" aria-hidden="true" />
    </section>
  </div>
</template>

<style scoped>
.review-stack-rail, .review-stack-list { display: grid; align-content: start; min-width: 0; }
.review-stack-list--virtual { overflow-y: auto; }
.review-stack-list > .review-stack-row { box-sizing: border-box; overflow: hidden; }
.review-stack-row--unrelated { opacity: 0.6; }
.review-stack-files { padding: var(--gc-size-12); border-top: var(--gc-size-1) solid var(--gc-bd); }
.review-stack-files--virtual { overflow-y: auto; }
.review-stack-file-copy { display: grid; min-width: 0; gap: var(--gc-size-4); }
.review-stack-file-path { display: flex; min-width: 0; overflow: hidden; color: var(--gc-tx); font-family: var(--gc-font-mono); white-space: nowrap; }
.review-stack-file-directory { flex: 0 1 auto; min-width: 0; overflow: hidden; color: var(--gc-tx3); text-overflow: ellipsis; direction: rtl; text-align: left; }
.review-stack-file-separator { flex: none; color: var(--gc-tx3); }
.review-stack-file-basename { flex: none; max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
.review-stack-file-meta { display: flex; min-width: 0; align-items: center; gap: var(--gc-size-4); overflow: hidden; white-space: nowrap; color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
.review-stack-row { min-width: var(--gc-review-stack-row-min-width); }
.review-stack-bar { align-self: stretch; width: var(--gc-size-2); border-radius: var(--gc-size-2); }
.review-stack-row[data-review-priority='primary'] .review-stack-bar { background: var(--gc-review-primary); }
.review-stack-row[data-review-priority='secondary'] .review-stack-bar { background: var(--gc-review-secondary); }
.review-stack-row[data-review-priority='skim'] .review-stack-bar { background: var(--gc-review-skim); }
.review-stack-row[aria-current='true'] .review-stack-bar { background: var(--gc-ac); }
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
