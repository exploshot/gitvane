<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ComponentPublicInstance } from 'vue'
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcDiffHunk from '@/components/molecules/GcDiffHunk.vue'
import GcPrCommentComposer from '@/components/molecules/GcPrCommentComposer.vue'
import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { parseProviderPatch } from '@/composables/useProviderPatch'
import { patchDownloadFileName } from '@/composables/usePatchDownloadName'
import { resolveDiffSide, resolveLineNumber } from '@/composables/useAnchorContext'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { toReviewThreadComment } from '@/composables/useReviewThreadComments'
import { DIFF_NEXT_HUNK_SHORTCUT, DIFF_PREVIOUS_HUNK_SHORTCUT, matchesKeyboardShortcut } from '@/constants/keyboardShortcuts'
import {
  REVIEW_DIFF_COPY, REVIEW_DIFF_MODE_OPTIONS, REVIEW_DIFF_STICKY_PX,
  REVIEW_FILE_LIST_OVERSCAN_ROWS, REVIEW_FILE_PATH_TRUNCATE_LENGTH, REVIEW_FILE_ROW_HEIGHT_PX,
  reviewDiffKindLabel, reviewOpenHunkCount, truncateMiddlePath,
} from '@/constants/reviewDiff'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import { useReviewDiffPreferencesStore } from '@/stores/reviewDiffPreferences'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import type { DiffHunk, DiffLine, ProviderChangedFile, ProviderReviewComment, ReviewAnchor, ReviewPriority } from '@/types/generated/bindings'

const props = defineProps<{ files: readonly ProviderChangedFile[]; selectedPath?: string | null
  reviewTabId?: string | null; baseOid?: string | null; headOid?: string | null
  comments?: readonly ProviderReviewComment[]; prAuthor?: string; selectedAnchor?: ReviewAnchor | null; localAnalysisMode?: boolean;
  filesPageError?: string | null; filesAutoPaging?: boolean; priorityByPath?: Readonly<Record<string, ReviewPriority>> }>()
const emit = defineEmits<{ selectedPath: [value: string | null]; retryFiles: [] }>()

const preferences = useReviewDiffPreferencesStore()
const { mode } = storeToRefs(preferences)
const drafts = useReviewDraftsStore()

const commentingLine = ref<DiffLine | null>(null)
const commentingPath = ref<string | null>(null)
const commentingTrigger = ref<HTMLButtonElement | null>(null)
const lineComposer = ref<{ focus: () => void } | null>(null)
const replyingKey = ref<string | null>(null)
const editingCommentId = ref<string | null>(null)
const actionError = ref<string | null>(null)
const draftRecord = computed(() => (props.reviewTabId ? drafts.records[props.reviewTabId] : undefined))
const draftsUnavailable = computed(() => draftRecord.value?.syncState === 'unavailable')
const draftsResolving = computed(() => draftRecord.value?.syncState === 'resolving')
const draftsSaving = computed(() => draftRecord.value?.syncState === 'saving')
// see NGG-232 M3: backend rejects content mutation outside Drafting
// (draft_comment.rs ensure_content_mutable); mirror that in the UI gate.
const draftLocked = computed(() => {
  const state = draftRecord.value?.draft?.state
  return state !== undefined && state !== 'drafting'
})
const commentActionsDisabled = computed(() => props.localAnalysisMode || draftsUnavailable.value || draftsResolving.value || draftLocked.value)
function lineKey(line: DiffLine): string {
  const lineNumber = resolveLineNumber(line)
  return lineNumber === null ? `${resolveDiffSide(line)}:none:${line.content}` : `${resolveDiffSide(line)}:${lineNumber}`
}
function commentLineLabel(line: DiffLine): string | undefined {
  const lineNumber = resolveLineNumber(line)
  return lineNumber === null ? undefined : draftCopy.addCommentAt(resolveDiffSide(line), lineNumber)
}
function commentActionTitle(): string | undefined {
  if (draftsUnavailable.value) return draftRecord.value?.error ?? draftCopy.unavailable
  return draftLocked.value ? draftCopy.unconfirmedTitle : undefined
}
function lineHasExpandedContent(path: string, line: DiffLine): boolean {
  return commentsFor(path, line).length > 0
    || publishedThreadFor(path, line).length > 0
    || activeComposerMatches(line)
    || replyingKey.value === lineKey(line)
}
function commentsFor(path: string, line: DiffLine): readonly { id: string; body: string }[] {
  if (!props.reviewTabId) return []
  const lineNumber = resolveLineNumber(line)
  if (lineNumber === null) return []
  const comments = drafts.records[props.reviewTabId]?.draft?.comments ?? []
  const side = resolveDiffSide(line)
  return comments.filter((comment) => comment.path === path && comment.side === side
    && comment.lineStart <= lineNumber && lineNumber <= comment.lineEnd)
}
// see NGG-232 L1: ProviderReviewComment has no side field (shared-types
// provider.rs), so a same-line old/new-side collision can't be split here.
function publishedThreadFor(path: string, line: DiffLine): readonly ProviderReviewComment[] {
  const lineNumber = resolveLineNumber(line)
  if (lineNumber === null) return []
  const all = props.comments ?? []
  const roots = all.filter((comment) => comment.path === path && comment.line !== null && Number(comment.line) === lineNumber)
  if (roots.length === 0) return []
  const threadIds = new Set(roots.map((comment) => comment.threadId).filter((id): id is string => id !== null))
  if (threadIds.size === 0) return roots
  return all.filter((comment) => (comment.threadId !== null && threadIds.has(comment.threadId))
    || (comment.path === path && comment.line !== null && Number(comment.line) === lineNumber))
}
function openComposer(line: DiffLine, event: MouseEvent): void {
  if (commentActionsDisabled.value) return
  const path = selectedFile.value?.path
  if (path === undefined) return
  actionError.value = null
  commentingLine.value = line
  commentingPath.value = path
  commentingTrigger.value = event.currentTarget instanceof HTMLButtonElement ? event.currentTarget : null
  replyingKey.value = null
  void nextTick(() => lineComposer.value?.focus())
}
function hunkContainsActiveLine(hunk: DiffHunk): boolean {
  const active = commentingLine.value
  if (active === null || commentingPath.value !== selectedFile.value?.path) return false
  return hunk.lines.some(line => lineKey(line) === lineKey(active))
}
function activeComposerMatches(line: DiffLine): boolean {
  return commentingLine.value !== null && commentingPath.value === selectedFile.value?.path
    && lineKey(commentingLine.value) === lineKey(line)
}
function closeComposer(): void {
  const trigger = commentingTrigger.value
  commentingLine.value = null
  commentingPath.value = null
  commentingTrigger.value = null
  void nextTick(() => {
    if (trigger?.isConnected) trigger.focus()
  })
}
function openReply(line: DiffLine): void {
  if (commentActionsDisabled.value) return
  actionError.value = null
  replyingKey.value = lineKey(line)
  closeComposer()
}
function closeReply(): void { replyingKey.value = null }
// see NGG-232 M4/M5: refuse with a stated reason instead of silently
// discarding — no placeholder hash, no anchoring at a fabricated line 0.
async function saveLineComment(path: string, line: DiffLine, body: string): Promise<void> {
  const reviewTabId = props.reviewTabId
  const baseOid = props.baseOid
  const headOid = props.headOid
  if (!reviewTabId || !baseOid || !headOid) return
  if (commentActionsDisabled.value) { actionError.value = draftCopy.unavailable; return }
  const lineNumber = resolveLineNumber(line)
  if (lineNumber === null) {
    actionError.value = draftCopy.anchorUnavailable
    return
  }
  const side = resolveDiffSide(line)
  let contextHash: string | null
  try {
    contextHash = await drafts.resolveAnchorContextHash(reviewTabId, path, side, lineNumber, baseOid, headOid)
  } catch {
    // see NGG-232 round3: a thrown error is a real backend failure, distinct
    // from the structural "cannot anchor yet" null case below.
    actionError.value = draftCopy.anchorCheckFailed
    return
  }
  if (contextHash === null) {
    actionError.value = draftCopy.anchorUnavailable
    return
  }
  const saved = drafts.upsertComment(reviewTabId, baseOid, headOid, contextHash, {
    path,
    side,
    lineStart: lineNumber,
    lineEnd: lineNumber,
    anchorHeadOid: headOid,
    body,
  })
  if (saved === null) {
    actionError.value = draftsUnavailable.value ? (draftRecord.value?.error ?? draftCopy.unavailable) : draftCopy.saveFailed
    return
  }
  actionError.value = null
  closeComposer()
  closeReply()
}
function saveSelectedLineComment(line: DiffLine, body: string): void {
  const path = selectedFile.value?.path
  if (path === undefined) return
  void saveLineComment(path, line, body)
}
function saveActiveLineComment(body: string): void {
  const line = commentingLine.value
  const path = commentingPath.value
  if (line === null || path === null) return
  void saveLineComment(path, line, body)
}
async function removeLineComment(commentId: string): Promise<void> {
  if (!props.reviewTabId || commentActionsDisabled.value) return
  const removed = await drafts.removeComment(props.reviewTabId, commentId)
  actionError.value = removed ? null : draftCopy.deleteFailed
}
function startEditComment(commentId: string): void {
  if (commentActionsDisabled.value) return
  editingCommentId.value = commentId
}
function cancelEditComment(): void { editingCommentId.value = null }
function saveEditComment(commentId: string, body: string): void {
  if (!props.reviewTabId || commentActionsDisabled.value) return
  drafts.updateCommentBody(props.reviewTabId, commentId, body)
  editingCommentId.value = null
}

const resolvedIndex = computed(() => {
  const index = props.files.findIndex(file => file.path === props.selectedPath || file.previousPath === props.selectedPath)
  if (index >= 0) return index
  return props.files.length > 0 ? 0 : -1
})
const selectedFile = computed<ProviderChangedFile | null>(() => resolvedIndex.value >= 0 ? props.files[resolvedIndex.value] ?? null : null)
const hunks = computed(() => parseProviderPatch(selectedFile.value?.patch ?? null))
const currentAnchor = computed(() => {
  const anchor = props.selectedAnchor
  if (anchor === null || anchor === undefined || anchor.baseOid !== props.baseOid || anchor.headOid !== props.headOid) return null
  return anchor
})
watch([currentAnchor, hunks], ([anchor]) => {
  if (anchor === null) return
  const index = hunks.value.findIndex((hunk) => hunk.lines.some((line) => {
    const number = resolveLineNumber(line)
    return number !== null && resolveDiffSide(line) === anchor.side && number >= anchor.lineStart && number <= anchor.lineEnd
  }))
  if (index >= 0) focusHunk(index)
})

function selectPath(path: string | null): void {
  emit('selectedPath', path)
}

const filesRef = computed(() => props.files)
const { containerRef: fileListRef, visibleItems: visibleFiles, range: fileRange, totalHeightPx: fileListHeightPx, onScroll: onFileListScroll } =
  useFixedRowVirtualizer(filesRef, REVIEW_FILE_ROW_HEIGHT_PX, REVIEW_FILE_LIST_OVERSCAN_ROWS)
function fileRowTitle(item: ProviderChangedFile): string {
  return item.previousPath && item.previousPath !== item.path ? `${item.previousPath} → ${item.path}` : item.path
}
function fileRowLabel(item: ProviderChangedFile): string {
  return truncateMiddlePath(fileRowTitle(item), REVIEW_FILE_PATH_TRUNCATE_LENGTH)
}
function ensureFileVisible(index: number): void {
  const container = fileListRef.value
  if (container === null) return
  const top = index * REVIEW_FILE_ROW_HEIGHT_PX
  if (top < container.scrollTop) container.scrollTop = top
  else if (top + REVIEW_FILE_ROW_HEIGHT_PX > container.scrollTop + container.clientHeight) {
    container.scrollTop = top + REVIEW_FILE_ROW_HEIGHT_PX - container.clientHeight
  }
  container.dispatchEvent(new Event('scroll'))
}
function focusFile(index: number): void {
  ensureFileVisible(index)
  void nextTick(() => {
    fileListRef.value?.querySelector<HTMLButtonElement>(`[data-file-index="${index}"]`)?.focus()
  })
}
watch(() => resolvedIndex.value, (index) => { if (index >= 0) ensureFileVisible(index) })
function stepFile(delta: number): void {
  if (props.files.length === 0) return
  const next = (resolvedIndex.value + delta + props.files.length) % props.files.length
  selectPath(props.files[next]!.path)
  focusFile(next)
}
function onFileListKeydown(event: KeyboardEvent): void {
  if (props.files.length === 0) return
  if (event.key === 'ArrowDown') { event.preventDefault(); stepFile(1) }
  else if (event.key === 'ArrowUp') { event.preventDefault(); stepFile(-1) }
  else if (event.key === 'Home') { event.preventDefault(); selectPath(props.files[0]!.path); focusFile(0) }
  else if (event.key === 'End') { event.preventDefault(); const last = props.files.length - 1; selectPath(props.files[last]!.path); focusFile(last) }
}

const openHunks = ref<Set<number>>(new Set())
const activeHunkIndex = ref(0)
const selectedPriority = computed<ReviewPriority | null>(() => {
  const path = selectedFile.value?.path
  if (path === undefined) return null
  return props.priorityByPath?.[path] ?? null
})
watch([hunks, selectedPriority], ([list, priority]) => {
  const open = reviewOpenHunkCount(list.length, priority)
  openHunks.value = new Set(list.slice(0, open).map((_, index) => index))
  activeHunkIndex.value = 0
}, { immediate: true })
const collapsedHunkCount = computed(() => hunks.value.length - openHunks.value.size)
const hunkBulkLabel = computed(() => {
  if (openHunks.value.size === 0) return REVIEW_DIFF_COPY.collapsedHunks(hunks.value.length)
  return collapsedHunkCount.value > 0 ? REVIEW_DIFF_COPY.expandAllHunks : REVIEW_DIFF_COPY.collapseAllHunks
})
function toggleAllHunks(): void {
  openHunks.value = collapsedHunkCount.value > 0 ? new Set(hunks.value.map((_, index) => index)) : new Set()
}
function isHunkOpen(index: number): boolean { return openHunks.value.has(index) }
function setLineComposerRef(instance: Element | ComponentPublicInstance | null): void {
  lineComposer.value = instance as unknown as { focus: () => void } | null
}
function onHunkToggle(index: number, event: Event): void {
  const open = (event.target as HTMLDetailsElement).open
  const next = new Set(openHunks.value)
  if (open) next.add(index)
  else next.delete(index)
  openHunks.value = next
}

const hunkSummaries = ref<(HTMLElement | null)[]>([])
function setHunkSummaryRef(instance: Element | ComponentPublicInstance | null, index: number): void {
  hunkSummaries.value[index] = instance instanceof HTMLElement ? instance : null
}
function focusHunk(index: number): void {
  if (hunks.value.length === 0) return
  const clamped = Math.max(0, Math.min(index, hunks.value.length - 1))
  activeHunkIndex.value = clamped
  const next = new Set(openHunks.value)
  next.add(clamped)
  openHunks.value = next
  void nextTick(() => hunkSummaries.value[clamped]?.focus())
}
function goToHunk(delta: number): void {
  focusHunk(activeHunkIndex.value + delta)
}
function onDiffPaneKeydown(event: KeyboardEvent): void {
  if (matchesKeyboardShortcut(event, DIFF_PREVIOUS_HUNK_SHORTCUT)) { event.preventDefault(); goToHunk(-1) }
  else if (matchesKeyboardShortcut(event, DIFF_NEXT_HUNK_SHORTCUT)) { event.preventDefault(); goToHunk(1) }
}

function downloadPatch(): void {
  const file = selectedFile.value
  if (file === null || file.patch === null) return
  const blob = new Blob([file.patch], { type: 'text/x-diff' })
  const url = URL.createObjectURL(blob)
  const anchor = document.createElement('a')
  anchor.href = url
  anchor.download = patchDownloadFileName(file.path)
  anchor.click()
  setTimeout(() => URL.revokeObjectURL(url), 0)
}
</script>

<template>
  <section :aria-label="REVIEW_DIFF_COPY.files" class="diff-viewer">
    <div class="diff-toolbar">
      <GcSettingsSegmented :label="REVIEW_DIFF_COPY.viewMode" :model-value="mode" :options="REVIEW_DIFF_MODE_OPTIONS" @update:model-value="preferences.setMode($event)" />
      <div class="flex items-center gap-gc-4">
        <GcButton :disabled="files.length === 0" @click="stepFile(-1)">{{ REVIEW_DIFF_COPY.previousFile }}</GcButton>
        <GcButton :disabled="files.length === 0" @click="stepFile(1)">{{ REVIEW_DIFF_COPY.nextFile }}</GcButton>
      </div>
      <div class="flex items-center gap-gc-4">
        <GcButton :disabled="hunks.length === 0" @click="goToHunk(-1)">{{ REVIEW_DIFF_COPY.previousHunk }}</GcButton>
        <GcButton :disabled="hunks.length === 0" @click="goToHunk(1)">{{ REVIEW_DIFF_COPY.nextHunk }}</GcButton>
      </div>
      <div class="ml-auto flex items-center gap-gc-8">
        <span v-if="draftsUnavailable" class="text-gc-11 text-tx3" role="status">{{ draftRecord?.error ?? draftCopy.unavailable }}</span>
        <span v-else-if="draftsSaving" class="text-gc-11 text-tx3" role="status">{{ draftCopy.saving }}</span>
        <span v-else-if="draftRecord?.syncState === 'saved'" class="text-gc-11 text-tx3" role="status">{{ draftCopy.saved }}</span>
        <GcMenuButton :label="REVIEW_DIFF_COPY.fileActions" trigger-class="diff-overflow-trigger">
          {{ REVIEW_DIFF_COPY.fileActionsGlyph }}
          <template #panel>
            <button type="button" class="diff-overflow-item" :disabled="selectedFile === null || selectedFile.patch === null" @click="downloadPatch">{{ REVIEW_DIFF_COPY.downloadPatch }}</button>
          </template>
        </GcMenuButton>
      </div>
    </div>
    <div class="diff-layout">
      <GcIsland class="diff-file-list">
        <div v-if="files.length > 0" ref="fileListRef" role="listbox" :aria-label="REVIEW_DIFF_COPY.files" class="diff-file-scroll" tabindex="0" @scroll="onFileListScroll" @keydown="onFileListKeydown">
          <div class="diff-file-track" :style="{ height: `${fileListHeightPx}px` }">
            <button v-for="(item, visibleIndex) in visibleFiles" :key="item.path" :data-file-index="fileRange.first + visibleIndex" type="button" role="option"
              :aria-selected="(fileRange.first + visibleIndex) === resolvedIndex" :tabindex="(fileRange.first + visibleIndex) === resolvedIndex ? 0 : -1"
              class="diff-file-row flex min-w-0 items-center justify-between gap-gc-8 rounded-gc-6 p-gc-8 text-left text-gc-12"
              :class="(fileRange.first + visibleIndex) === resolvedIndex ? 'bg-elev2 text-ac' : 'text-tx2'"
              :style="{ top: `${(fileRange.first + visibleIndex) * REVIEW_FILE_ROW_HEIGHT_PX}px`, height: `${REVIEW_FILE_ROW_HEIGHT_PX}px` }"
              :title="fileRowTitle(item)" @click="selectPath(item.path)">
              <span class="min-w-0 truncate">{{ fileRowLabel(item) }}</span>
              <small class="shrink-0 text-tx3">{{ reviewDiffKindLabel(item.kind) }}</small>
            </button>
          </div>
        </div>
        <p v-if="files.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.noFiles }}</p>
        <p v-if="filesAutoPaging" role="status" class="diff-file-list-status">{{ REVIEW_DIFF_COPY.loadingFiles }}</p>
        <p v-if="filesPageError" role="alert" class="diff-file-list-status diff-file-list-error">
          {{ filesPageError }}
          <button type="button" class="diff-file-retry" @click="emit('retryFiles')">{{ REVIEW_DIFF_COPY.retryFiles }}</button>
        </p>
      </GcIsland>
      <GcIsland data-ui="pr-diff-pane" class="diff-pane" :style="{ '--diff-file-header-height': `${REVIEW_DIFF_STICKY_PX.fileHeader}px`, '--diff-hunk-summary-height': `${REVIEW_DIFF_STICKY_PX.hunkSummary}px` }" @keydown="onDiffPaneKeydown">
        <template v-if="selectedFile">
          <header class="diff-file-header flex items-center gap-gc-8 border-b border-bd px-gc-12 text-gc-12">
            <span class="min-w-0 truncate font-mono" :title="selectedFile.path">
              <template v-if="selectedFile.previousPath && selectedFile.previousPath !== selectedFile.path">{{ selectedFile.previousPath }} → </template>{{ selectedFile.path }}
            </span>
            <span class="shrink-0 text-tx3">{{ reviewDiffKindLabel(selectedFile.kind) }}</span>
            <span v-if="selectedFile.additions !== null" class="shrink-0 text-diff-addition">+{{ selectedFile.additions }}</span>
            <span v-if="selectedFile.deletions !== null" class="shrink-0 text-diff-deletion">−{{ selectedFile.deletions }}</span>
            <button v-if="hunks.length > 0" type="button" class="diff-hunk-bulk ml-auto shrink-0" @click="toggleAllHunks">{{ hunkBulkLabel }}</button>
          </header>
          <p v-if="selectedFile.binary" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.binary }}</p>
          <p v-else-if="selectedFile.patch === null" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.patchUnavailable }}</p>
          <p v-else-if="hunks.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.noHunks }}</p>
          <div v-else class="flex min-w-0 flex-col gap-gc-8 p-gc-8">
            <details v-for="(hunk, index) in hunks" :key="index" :open="isHunkOpen(index)" class="min-w-0 rounded-gc-6 border border-bd" @toggle="onHunkToggle(index, $event)">
              <summary :ref="instance => setHunkSummaryRef(instance, index)" class="diff-hunk-summary cursor-pointer select-none truncate rounded-t-gc-6 bg-elev px-gc-8 font-mono text-gc-11 text-tx2 focus-visible:outline focus-visible:outline-ac" @click="activeHunkIndex = index">
                {{ REVIEW_DIFF_COPY.hunkSummary(index + 1, hunks.length) }}
              </summary>
              <GcDiffHunk v-if="isHunkOpen(index)" :hunk="hunk" :mode="mode" :selected-anchor="currentAnchor" :bounded="!hunkContainsActiveLine(hunk)" :active-line="hunkContainsActiveLine(hunk) ? commentingLine : null">
                <template v-if="reviewTabId && baseOid && headOid" #line-affordance="{ line }">
                  <button v-if="line && commentLineLabel(line)" type="button" class="line-comment-affordance" :disabled="commentActionsDisabled"
                    :aria-label="commentLineLabel(line)" :title="commentActionTitle()"
                    @click="openComposer(line, $event)">{{ REVIEW_DIFF_COPY.addCommentGlyph }}</button>
                </template>
                <template v-if="reviewTabId && baseOid && headOid" #line-actions="{ line }">
                  <div v-if="line && selectedFile && lineHasExpandedContent(selectedFile.path, line)" class="rv-line-actions rv-line-actions--expanded">
                    <GcPrCommentThread
                      v-if="publishedThreadFor(selectedFile.path, line).length > 0"
                      :comments="publishedThreadFor(selectedFile.path, line).map(toReviewThreadComment)"
                      :pr-author="prAuthor ?? ''"
                      :resolved="publishedThreadFor(selectedFile.path, line).some(comment => comment.resolved === true)"
                      resolve-disabled
                      :resolve-disabled-reason="draftCopy.resolveUnsupported"
                      :reply-disabled="commentActionsDisabled"
                      :reply-disabled-reason="draftsUnavailable ? (draftRecord?.error ?? draftCopy.unavailable) : draftCopy.unconfirmedTitle"
                      :replying="replyingKey === lineKey(line)"
                      @start-reply="openReply(line)"
                      @cancel-reply="closeReply"
                      @reply="body => saveSelectedLineComment(line, body)"
                    />
                    <ul v-if="commentsFor(selectedFile.path, line).length > 0" class="rv-line-comments">
                      <li v-for="comment in commentsFor(selectedFile.path, line)" :key="comment.id">
                        <GcPrCommentComposer v-if="editingCommentId === comment.id" :initial-body="comment.body"
                          :saving="draftsSaving" :save-label="draftCopy.saveDraft"
                          :disabled="commentActionsDisabled" :disabled-reason="draftsUnavailable ? (draftRecord?.error ?? draftCopy.unavailable) : (draftLocked ? draftCopy.unconfirmedTitle : undefined)"
                          @save="body => saveEditComment(comment.id, body)" @cancel="cancelEditComment" />
                        <template v-else>
                          <span class="rv-line-comment-pending">{{ draftCopy.pending }}</span>
                          <div class="rv-line-comment-body" v-html="renderSafeMarkdown(comment.body)" />
                          <button type="button" :disabled="commentActionsDisabled" @click="startEditComment(comment.id)">{{ draftCopy.editComment }}</button>
                          <button type="button" :disabled="commentActionsDisabled" @click="void removeLineComment(comment.id)">{{ draftCopy.cancel }}</button>
                        </template>
                      </li>
                    </ul>
                    <GcPrCommentComposer v-if="activeComposerMatches(line)" :ref="setLineComposerRef"
                      inline :context-label="commentLineLabel(line)" :context-path="selectedFile.path"
                      :status-label="draftsSaving ? draftCopy.saving : (draftRecord?.syncState === 'saved' ? draftCopy.saved : undefined)"
                      :saving="draftsSaving" :save-label="draftCopy.addComment"
                      :disabled="commentActionsDisabled" :disabled-reason="commentActionTitle()"
                      @save="saveActiveLineComment" @cancel="closeComposer" />
                    <p v-if="actionError && (activeComposerMatches(line) || replyingKey === lineKey(line))" role="alert" class="rv-line-error">{{ actionError }}</p>
                  </div>
                </template>
              </GcDiffHunk>
            </details>
          </div>
        </template>
        <p v-else class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.selectFile }}</p>
      </GcIsland>
    </div>
  </section>
</template>

<style scoped>
.diff-viewer { display: flex; min-width: 0; min-height: 0; flex: 1; flex-direction: column; gap: var(--gc-size-8); color: var(--gc-tx); }
.diff-toolbar { display: flex; flex: none; flex-wrap: wrap; align-items: center; gap: var(--gc-size-6); min-height: var(--gc-size-34); border-bottom: var(--gc-size-1) solid var(--gc-bd); padding-bottom: var(--gc-size-6); }
.diff-layout { display: grid; min-width: 0; min-height: 0; flex: 1; grid-template-columns: minmax(var(--gc-size-180), 18rem) minmax(0, 1fr); gap: var(--gc-size-8); }
.diff-file-list { display: flex; min-height: 0; flex-direction: column; gap: var(--gc-size-2); overflow: hidden; padding: var(--gc-size-6); }
.diff-file-scroll { flex: 1; min-height: 0; overflow-y: auto; }
.diff-file-track { position: relative; width: 100%; }
.diff-file-row { position: absolute; left: 0; width: 100%; }
.diff-file-list-status { flex: none; padding: var(--gc-size-6) var(--gc-size-8); font-size: var(--gc-size-11); color: var(--gc-tx3); }
.diff-file-list-error { color: var(--gc-red); display: flex; align-items: center; gap: var(--gc-size-8); }
.diff-file-retry { text-decoration: underline; }
.diff-pane { display: flex; min-width: 0; min-height: 0; flex: 1; flex-direction: column; overflow-y: auto; }
.diff-file-header { position: sticky; top: 0; z-index: 3; height: var(--diff-file-header-height); flex: none; background: var(--gc-panel); }
.diff-hunk-bulk { flex: none; border-radius: var(--gc-size-6); padding: 0 var(--gc-size-6); color: var(--gc-tx3); }
.diff-hunk-bulk:hover, .diff-hunk-bulk:focus-visible { background: var(--gc-elev2); color: var(--gc-tx); outline: var(--gc-size-1) solid var(--gc-ac); }
.diff-hunk-summary { position: sticky; top: var(--diff-file-header-height); z-index: 2; height: var(--diff-hunk-summary-height); line-height: var(--diff-hunk-summary-height); }
.diff-overflow-trigger { min-width: var(--gc-size-24); height: var(--gc-size-24); border-radius: var(--gc-size-6); color: var(--gc-tx3); }
.diff-overflow-trigger:hover, .diff-overflow-trigger:focus-visible { background: var(--gc-elev2); color: var(--gc-tx); }
.diff-overflow-item { display: block; width: 100%; border-radius: var(--gc-size-4); padding: var(--gc-size-4) var(--gc-size-8); text-align: left; }
.diff-overflow-item:hover:not(:disabled), .diff-overflow-item:focus-visible { background: var(--gc-elev2); }
.diff-overflow-item:disabled { opacity: var(--gc-dimmed); }
.rv-line-actions { font-size: var(--gc-size-12); }
.rv-line-actions--expanded { display: grid; gap: var(--gc-size-4); padding: var(--gc-size-4) 0 var(--gc-size-6) var(--gc-review-gutter-width, var(--gc-size-56)); }
.rv-line-comments { display: grid; gap: var(--gc-size-4); }
.rv-line-comments li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); padding: var(--gc-size-4) var(--gc-size-8); }
.rv-line-comment-pending { font-size: var(--gc-size-10); padding: var(--gc-size-1) var(--gc-size-6); border-radius: var(--gc-size-14); background: var(--gc-ac); color: var(--gc-bg); }
.rv-line-comment-body { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.rv-line-comments button { text-decoration: underline; }
.rv-line-error { color: var(--gc-red); }
@media (max-width: 760px) {
  .diff-layout { grid-template-columns: 1fr; grid-template-rows: minmax(var(--gc-size-96), 25%) minmax(0, 1fr); }
  .diff-toolbar > div:last-child { width: 100%; margin-left: 0; }
}
</style>
