<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ComponentPublicInstance } from 'vue'
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcDiffHunk from '@/components/molecules/GcDiffHunk.vue'
import GcPrCommentComposer from '@/components/molecules/GcPrCommentComposer.vue'
import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import { parseProviderPatch } from '@/composables/useProviderPatch'
import { patchDownloadFileName } from '@/composables/usePatchDownloadName'
import { resolveDiffSide, resolveLineNumber } from '@/composables/useAnchorContext'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { toReviewThreadComment } from '@/composables/useReviewThreadComments'
import { DIFF_NEXT_HUNK_SHORTCUT, DIFF_PREVIOUS_HUNK_SHORTCUT, matchesKeyboardShortcut } from '@/constants/keyboardShortcuts'
import { REVIEW_DIFF_COPY, REVIEW_DIFF_MODE_OPTIONS, reviewDiffKindLabel } from '@/constants/reviewDiff'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import { useReviewDiffPreferencesStore } from '@/stores/reviewDiffPreferences'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import type { DiffLine, ProviderChangedFile, ProviderReviewComment, ReviewAnchor } from '@/types/generated/bindings'

const props = defineProps<{ files: readonly ProviderChangedFile[]; selectedPath?: string | null
  reviewTabId?: string | null; baseOid?: string | null; headOid?: string | null
  comments?: readonly ProviderReviewComment[]; prAuthor?: string; selectedAnchor?: ReviewAnchor | null; localAnalysisMode?: boolean }>()
const emit = defineEmits<{ selectedPath: [value: string | null] }>()

const preferences = useReviewDiffPreferencesStore()
const { mode } = storeToRefs(preferences)
const drafts = useReviewDraftsStore()

const commentingKey = ref<string | null>(null)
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
function lineHasExpandedContent(path: string, line: DiffLine): boolean {
  return commentsFor(path, line).length > 0
    || publishedThreadFor(path, line).length > 0
    || commentingKey.value === lineKey(line)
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
function openComposer(line: DiffLine): void {
  if (commentActionsDisabled.value) return
  actionError.value = null
  commentingKey.value = lineKey(line)
  replyingKey.value = null
}
function closeComposer(): void { commentingKey.value = null }
function openReply(line: DiffLine): void {
  if (commentActionsDisabled.value) return
  actionError.value = null
  replyingKey.value = lineKey(line)
  commentingKey.value = null
}
function closeReply(): void { replyingKey.value = null }
// see NGG-232 M4/M5: refuse with a stated reason instead of silently
// discarding — no placeholder hash, no anchoring at a fabricated line 0.
async function saveLineComment(line: DiffLine, body: string): Promise<void> {
  const path = selectedFile.value?.path
  const reviewTabId = props.reviewTabId
  const baseOid = props.baseOid
  const headOid = props.headOid
  if (!reviewTabId || !baseOid || !headOid || path === undefined) return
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

const fileButtons = ref<(HTMLButtonElement | null)[]>([])
function setFileButtonRef(instance: Element | ComponentPublicInstance | null, index: number): void {
  fileButtons.value[index] = instance instanceof HTMLButtonElement ? instance : null
}
function focusFile(index: number): void {
  void nextTick(() => fileButtons.value[index]?.focus())
}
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
watch(hunks, list => { openHunks.value = new Set(list.map((_, index) => index)); activeHunkIndex.value = 0 }, { immediate: true })
function isHunkOpen(index: number): boolean { return openHunks.value.has(index) }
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
        <GcButton :disabled="selectedFile === null || selectedFile.patch === null" @click="downloadPatch">{{ REVIEW_DIFF_COPY.downloadPatch }}</GcButton>
      </div>
    </div>
    <div class="diff-layout">
      <GcIsland role="listbox" :aria-label="REVIEW_DIFF_COPY.files" class="diff-file-list" tabindex="0" @keydown="onFileListKeydown">
        <button v-for="(item, index) in files" :key="item.path" :ref="instance => setFileButtonRef(instance, index)" type="button" role="option" :aria-selected="index === resolvedIndex" :tabindex="index === resolvedIndex ? 0 : -1"
          class="flex min-w-0 items-center justify-between gap-gc-8 rounded-gc-6 p-gc-8 text-left text-gc-12" :class="index === resolvedIndex ? 'bg-elev2 text-ac' : 'text-tx2'" @click="selectPath(item.path)">
          <span class="min-w-0 break-words">{{ item.path }}</span>
          <small class="shrink-0 text-tx3">{{ reviewDiffKindLabel(item.kind) }}</small>
        </button>
        <p v-if="files.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.noFiles }}</p>
      </GcIsland>
      <GcIsland data-ui="pr-diff-pane" class="diff-pane" @keydown="onDiffPaneKeydown">
        <template v-if="selectedFile">
          <header class="flex flex-wrap items-center gap-gc-8 border-b border-bd p-gc-12 text-gc-12">
            <span class="min-w-0 break-words font-mono">
              <template v-if="selectedFile.previousPath && selectedFile.previousPath !== selectedFile.path">{{ selectedFile.previousPath }} → </template>{{ selectedFile.path }}
            </span>
            <span class="text-tx3">{{ reviewDiffKindLabel(selectedFile.kind) }}</span>
            <span v-if="selectedFile.additions !== null" class="text-diff-addition">+{{ selectedFile.additions }}</span>
            <span v-if="selectedFile.deletions !== null" class="text-diff-deletion">−{{ selectedFile.deletions }}</span>
          </header>
          <p v-if="selectedFile.binary" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.binary }}</p>
          <p v-else-if="selectedFile.patch === null" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.patchUnavailable }}</p>
          <p v-else-if="hunks.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ REVIEW_DIFF_COPY.noHunks }}</p>
          <div v-else class="flex min-w-0 flex-col gap-gc-8 p-gc-8">
            <details v-for="(hunk, index) in hunks" :key="index" :open="isHunkOpen(index)" class="min-w-0 overflow-hidden rounded-gc-6 border border-bd" @toggle="onHunkToggle(index, $event)">
              <summary :ref="instance => setHunkSummaryRef(instance, index)" class="cursor-pointer select-none break-words bg-elev p-gc-8 font-mono text-gc-11 text-tx2 focus-visible:outline focus-visible:outline-ac" @click="activeHunkIndex = index">
                {{ REVIEW_DIFF_COPY.hunkSummary(index + 1, hunks.length) }} · {{ hunk.header }}
              </summary>
              <GcDiffHunk v-if="isHunkOpen(index)" :hunk="hunk" :mode="mode" :selected-anchor="currentAnchor">
                <template v-if="reviewTabId && baseOid && headOid" #line-actions="{ line }">
                  <div v-if="line && selectedFile" class="rv-line-actions" :class="{ 'rv-line-actions--expanded': lineHasExpandedContent(selectedFile.path, line) }">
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
                      @reply="body => void saveLineComment(line, body)"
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
                    <GcPrCommentComposer v-if="commentingKey === lineKey(line)"
                      :saving="draftsSaving" :save-label="draftCopy.addComment"
                      :disabled="commentActionsDisabled" :disabled-reason="draftsUnavailable ? (draftRecord?.error ?? draftCopy.unavailable) : (draftLocked ? draftCopy.unconfirmedTitle : undefined)"
                      @save="body => void saveLineComment(line, body)" @cancel="closeComposer" />
                    <button v-else type="button" class="rv-line-add" :disabled="commentActionsDisabled" :title="draftsUnavailable ? (draftRecord?.error ?? draftCopy.unavailable) : (draftLocked ? draftCopy.unconfirmedTitle : undefined)" @click="openComposer(line)">{{ draftCopy.addComment }}</button>
                    <p v-if="actionError && (commentingKey === lineKey(line) || replyingKey === lineKey(line))" role="alert" class="rv-line-error">{{ actionError }}</p>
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
.diff-layout { display: grid; min-width: 0; min-height: 0; flex: 1; grid-template-columns: minmax(var(--gc-size-180), 24%) minmax(0, 1fr); gap: var(--gc-size-8); }
.diff-file-list { display: flex; min-height: 0; flex-direction: column; gap: var(--gc-size-2); overflow-y: auto; padding: var(--gc-size-6); }
.diff-pane { display: flex; min-width: 0; min-height: 0; flex-direction: column; overflow-y: auto; }
.rv-line-actions { position: relative; font-size: 12px; }
.rv-line-actions--expanded { display: grid; gap: 4px; padding: 4px 0 6px var(--gc-size-44); }
.rv-line-actions:not(.rv-line-actions--expanded) .rv-line-add { position: absolute; top: 0; left: var(--gc-size-44); }
.rv-line-add { justify-self: flex-start; color: var(--gc-tx3); text-decoration: underline; opacity: 0; pointer-events: none; }
.rv-line-add:disabled { text-decoration: none; cursor: not-allowed; }
.diff-line:hover .rv-line-add, .diff-line:focus-within .rv-line-add, .rv-line-actions:focus-within .rv-line-add { opacity: 1; pointer-events: auto; }
.rv-line-comments { display: grid; gap: 4px; }
.rv-line-comments li { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; border: 1px solid var(--gc-bd); border-radius: 6px; padding: 4px 8px; }
.rv-line-comment-pending { font-size: 10px; padding: 1px 6px; border-radius: 999px; background: var(--gc-ac); color: var(--gc-bg); }
.rv-line-comment-body { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.rv-line-comments button { text-decoration: underline; }
.rv-line-error { color: var(--gc-red); }
@media (max-width: 760px) {
  .diff-layout { grid-template-columns: 1fr; grid-template-rows: minmax(var(--gc-size-96), 25%) minmax(0, 1fr); }
  .diff-toolbar > div:last-child { width: 100%; margin-left: 0; }
}
</style>
