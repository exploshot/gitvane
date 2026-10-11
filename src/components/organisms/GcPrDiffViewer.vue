<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ComponentPublicInstance } from 'vue'
import { storeToRefs } from 'pinia'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcPrFileTree from '@/components/organisms/GcPrFileTree.vue'
import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'
import GcDependencyDiffInsights from '@/components/organisms/GcDependencyDiffInsights.vue'
import GcDiffHunk from '@/components/organisms/GcDiffHunk.vue'
import GcPrCommentComposer from '@/components/molecules/GcPrCommentComposer.vue'
import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import { resolveDiffSide, resolveLineNumber } from '@/composables/useAnchorContext'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { toReviewThreadComment } from '@/composables/useReviewThreadComments'
import { parseProviderPatch } from '@/composables/useProviderPatch'
import { patchDownloadFileName } from '@/composables/usePatchDownloadName'
import {
  DIFF_NEXT_HUNK_SHORTCUT, DIFF_PREVIOUS_HUNK_SHORTCUT,
  REVIEW_NEXT_FILE_SHORTCUT, REVIEW_PREVIOUS_FILE_SHORTCUT,
  matchesKeyboardShortcut,
} from '@/constants/keyboardShortcuts'
import {
  REVIEW_DIFF_COPY, REVIEW_DIFF_MODE_OPTIONS, REVIEW_DIFF_STICKY_PX,
  reviewDiffKindLabel, reviewOpenHunkCount,
} from '@/constants/reviewDiff'
import { REVIEW_FILE_TREE_COPY } from '@/constants/reviewFileTree'
import type { ReviewStackScope } from '@/constants/reviewFileTree'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import { useReviewDiffPreferencesStore } from '@/stores/reviewDiffPreferences'
import { useReviewLineComments } from '@/composables/useReviewLineComments'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useMessagesStore } from '@/stores/messages'
import type { DiffHunk, DiffLine, ProviderChangedFile, ProviderReviewComment, ReviewAnchor, ReviewPriority } from '@/types/generated/bindings'

const props = defineProps<{ files: readonly ProviderChangedFile[]; selectedPath?: string | null
  reviewTabId?: string | null; baseOid?: string | null; headOid?: string | null
  linkedRepositoryPath?: string | null
  linkedMergeBaseOid?: string | null
  comments?: readonly ProviderReviewComment[]; prAuthor?: string; selectedAnchor?: ReviewAnchor | null; localAnalysisMode?: boolean;
  filesTruncated?: number; filesAutoPaging?: boolean; filesPageError?: string | null; priorityByPath?: Readonly<Record<string, ReviewPriority>>
  expectedFileCount?: number | null
  stackScope?: ReviewStackScope | null }>()
const emit = defineEmits<{ selectedPath: [value: string | null]; clearStackScope: [] }>()

const preferences = useReviewDiffPreferencesStore()
const reviews = useReviewTabsStore()
const messages = useMessagesStore()
const { mode } = storeToRefs(preferences)

const lineComposer = ref<{ focus: () => void } | null>(null)
const lineComments = useReviewLineComments({
  reviewTabId: () => props.reviewTabId ?? null,
  baseOid: () => props.baseOid ?? null,
  headOid: () => props.headOid ?? null,
  comments: () => props.comments ?? [],
  prAuthor: () => props.prAuthor ?? '',
  localAnalysisMode: () => props.localAnalysisMode ?? false,
})
const {
  commentingLine,
  replyingKey,
  editingCommentId,
  actionError,
  draftRecord,
  draftsSaving,
  commentActionsDisabled,
  lineKey,
  commentLineLabel,
  commentAffordanceLabel,
  commentsFor,
  publishedThreadFor,
  lineHasExpandedContent,
  discardComposer,
  composerBody,
  setComposerBody,
  openReply,
  closeReply,
  saveActiveComposerComment: saveActiveLineComment,
  removeLineComment,
  startEditComment,
  cancelEditComment,
  saveEditComment,
} = lineComments
watch(actionError, failure => {
  if (failure) messages.add({ key: `${props.reviewTabId}:${props.selectedPath}:${failure}`, severity: 'error',
    source: draftCopy.addComment, text: failure, detail: props.selectedPath ?? undefined })
})
useBackgroundStatusTask({ kind: 'component-progress',
  status: () => ({ state: draftsSaving.value, error: draftRecord.value?.error ?? null }),
  repoPath: () => props.linkedRepositoryPath ?? null, subject: () => draftCopy.saving,
  identityKey: () => props.reviewTabId ?? null })
function openComposer(line: DiffLine, event: MouseEvent): void {
  if (commentActionsDisabled.value) return
  const path = selectedFile.value?.path
  if (path === undefined) return
  lineComments.openComposer(path, line, event.currentTarget instanceof HTMLElement ? event.currentTarget : null, () => lineComposer.value?.focus())
}
function hunkContainsActiveLine(hunk: DiffHunk): boolean {
  const active = commentingLine.value
  if (active === null || lineComments.commentingPath.value !== selectedFile.value?.path) return false
  return hunk.lines.some(line => lineKey(line) === lineKey(active))
}
function activeComposerMatches(line: DiffLine): boolean {
  const path = selectedFile.value?.path
  return path !== undefined && lineComments.activeComposerMatches(path, line)
}
function saveSelectedLineComment(line: DiffLine, body: string): void {
  const path = selectedFile.value?.path
  if (path === undefined) return
  void lineComments.saveLineComment(path, line, body)
}

const scopedFiles = computed<readonly ProviderChangedFile[]>(() => {
  const scope = props.stackScope
  if (scope === null || scope === undefined) return props.files
  const paths = new Set(scope.paths)
  return props.files.filter(file => paths.has(file.path) || (file.previousPath !== null && paths.has(file.previousPath)))
})
const resolvedIndex = computed(() => {
  const index = scopedFiles.value.findIndex(file => file.path === props.selectedPath || file.previousPath === props.selectedPath)
  if (index >= 0) return index
  return scopedFiles.value.length > 0 ? 0 : -1
})
const selectedFile = computed<ProviderChangedFile | null>(() => resolvedIndex.value >= 0 ? scopedFiles.value[resolvedIndex.value] ?? null : null)
const localDiff = ref<{ path: string; hunks: DiffHunk[] } | null>(null)
const localDiffFailedPath = ref<string | null>(null)
const localDiffLoading = ref(false)
let localDiffGeneration = 0
watch(
  [selectedFile, () => props.linkedRepositoryPath, () => props.linkedMergeBaseOid, () => props.headOid],
  async ([file, repoPath, mergeBaseOid, headOid]) => {
    const generation = ++localDiffGeneration
    localDiff.value = null
    localDiffFailedPath.value = null
    if (file?.patch !== null || file === null || repoPath === null || repoPath === undefined
      || mergeBaseOid === null || mergeBaseOid === undefined || headOid === null || headOid === undefined) {
      localDiffLoading.value = false
      return
    }
    localDiffLoading.value = true
    try {
      const result = await reviews.getLinkedRepositoryDiff(repoPath, mergeBaseOid, headOid, file.path)
      if (generation === localDiffGeneration && result.status === 'ok') {
        localDiff.value = { path: file.path, hunks: result.data.hunks }
      } else if (generation === localDiffGeneration) localDiffFailedPath.value = file.path
    } catch {
      if (generation === localDiffGeneration) localDiffFailedPath.value = file.path
    } finally {
      if (generation === localDiffGeneration) localDiffLoading.value = false
    }
  },
  { immediate: true },
)
const hunks = computed(() => {
  const file = selectedFile.value
  const recovered = localDiff.value
  if (file === null) return []
  if (file.patch === null && recovered?.path === file.path) return recovered.hunks
  return parseProviderPatch(file.patch)
})
const diffMode = computed(() => selectedFile.value?.kind === 'added'
  || selectedFile.value?.kind === 'removed' || selectedFile.value?.kind === 'deleted' ? 'unified' : mode.value)
const dependencyContext = computed<DependencyDiffContext>(() => ({
  repoPath: null, reviewTabId: props.reviewTabId ?? null,
  headRevision: props.headOid ?? null, baseRevision: props.baseOid ?? null,
  path: selectedFile.value?.path ?? '', hunks: hunks.value, surface: 'pr',
}))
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

const selectedFileHeaderTitle = computed(() => {
  const file = selectedFile.value
  if (file === null) return ''
  return file.previousPath && file.previousPath !== file.path
    ? REVIEW_FILE_TREE_COPY.renamedPath(file.path, file.previousPath) : file.path
})
const fileTreeRef = ref<InstanceType<typeof GcPrFileTree> | null>(null)
function stepFile(delta: number): void { fileTreeRef.value?.stepFile(delta) }
defineExpose({ stepFile })
function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false
  if (target.closest('input, textarea, select') !== null) return true
  const editable = target.closest('[contenteditable]')
  return editable !== null && editable.getAttribute('contenteditable') !== 'false'
}
function onViewerKeydown(event: KeyboardEvent): void {
  if (isEditableTarget(event.target)) return
  if (matchesKeyboardShortcut(event, REVIEW_PREVIOUS_FILE_SHORTCUT)) { event.preventDefault(); stepFile(-1) }
  else if (matchesKeyboardShortcut(event, REVIEW_NEXT_FILE_SHORTCUT)) { event.preventDefault(); stepFile(1) }
  else if (matchesKeyboardShortcut(event, DIFF_PREVIOUS_HUNK_SHORTCUT)) { event.preventDefault(); goToHunk(-1) }
  else if (matchesKeyboardShortcut(event, DIFF_NEXT_HUNK_SHORTCUT)) { event.preventDefault(); goToHunk(1) }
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
  <section
    :aria-label="REVIEW_DIFF_COPY.files"
    class="diff-viewer relative"
    @keydown="onViewerKeydown"
  >
    <div class="diff-toolbar">
      <GcSettingsSegmented
        :label="REVIEW_DIFF_COPY.viewMode"
        :model-value="mode"
        :options="REVIEW_DIFF_MODE_OPTIONS"
        @update:model-value="preferences.setMode($event)"
      />
      <div class="flex items-center gap-gc-4" role="group" :aria-label="REVIEW_DIFF_COPY.files">
        <GcTooltip :text="REVIEW_DIFF_COPY.navigationTooltip(REVIEW_DIFF_COPY.previousFile, REVIEW_DIFF_COPY.previousFileShortcut)">
          <template #default="{ describedBy }">
            <GcIconButton bordered tooltip icon="chevronLeft" :label="REVIEW_DIFF_COPY.previousFile" :disabled="scopedFiles.length === 0" :aria-describedby="describedBy" @click="stepFile(-1)" />
          </template>
        </GcTooltip>
        <GcTooltip :text="REVIEW_DIFF_COPY.navigationTooltip(REVIEW_DIFF_COPY.nextFile, REVIEW_DIFF_COPY.nextFileShortcut)">
          <template #default="{ describedBy }">
            <GcIconButton bordered tooltip icon="chevronRight" :label="REVIEW_DIFF_COPY.nextFile" :disabled="scopedFiles.length === 0" :aria-describedby="describedBy" @click="stepFile(1)" />
          </template>
        </GcTooltip>
      </div>
      <div class="flex items-center gap-gc-4" role="group" :aria-label="REVIEW_DIFF_COPY.hunks">
        <GcTooltip :text="REVIEW_DIFF_COPY.navigationTooltip(REVIEW_DIFF_COPY.previousHunk, REVIEW_DIFF_COPY.previousHunkShortcut)">
          <template #default="{ describedBy }">
            <GcIconButton bordered tooltip icon="chevronLeft" :label="REVIEW_DIFF_COPY.previousHunk" :disabled="hunks.length === 0" :aria-describedby="describedBy" @click="goToHunk(-1)" />
          </template>
        </GcTooltip>
        <GcTooltip :text="REVIEW_DIFF_COPY.navigationTooltip(REVIEW_DIFF_COPY.nextHunk, REVIEW_DIFF_COPY.nextHunkShortcut)">
          <template #default="{ describedBy }">
            <GcIconButton bordered tooltip icon="chevronRight" :label="REVIEW_DIFF_COPY.nextHunk" :disabled="hunks.length === 0" :aria-describedby="describedBy" @click="goToHunk(1)" />
          </template>
        </GcTooltip>
      </div>
      <div class="ml-auto flex items-center gap-gc-8">
        <span
          v-if="draftRecord?.syncState === 'saved'"
          class="text-gc-11 text-tx3"
          role="status"
        >
          {{ draftCopy.saved }}
        </span>
        <GcMenuButton :label="REVIEW_DIFF_COPY.fileActions"
          trigger-class="rounded-gc-4 border border-bd p-gc-6 text-tx3 hover:bg-elev hover:text-tx">
          <GcIcon name="moreHorizontal" />
          <template #panel>
            <GcMenuItem :disabled="selectedFile === null || selectedFile.patch === null" @click="downloadPatch">
              {{ REVIEW_DIFF_COPY.downloadPatch }}
            </GcMenuItem>
          </template>
        </GcMenuButton>
      </div>
    </div>
    <div class="diff-layout">
      <GcPrFileTree ref="fileTreeRef" :scoped-files="scopedFiles" :resolved-index="resolvedIndex"
        :files="files" :files-truncated="filesTruncated" :expected-file-count="expectedFileCount"
        :files-page-error="filesPageError" :stack-scope="stackScope"
        @selected-path="emit('selectedPath', $event)" @clear-stack-scope="emit('clearStackScope')" />
      <GcIsland
        data-ui="pr-diff-pane"
        class="diff-pane"
        :style="{ '--diff-file-header-height': `${REVIEW_DIFF_STICKY_PX.fileHeader}px`, '--diff-hunk-summary-height': `${REVIEW_DIFF_STICKY_PX.hunkSummary}px` }"
      >
        <template v-if="selectedFile">
          <header class="diff-file-header flex items-center gap-gc-8 border-b border-bd px-gc-12 text-gc-12">
            <span
              class="min-w-0 truncate font-mono"
              :title="selectedFileHeaderTitle"
            >
              {{ selectedFileHeaderTitle }}
            </span>
            <span class="shrink-0 text-tx3">
              {{ reviewDiffKindLabel(selectedFile.kind) }}
            </span>
            <span
              v-if="selectedFile.additions !== null"
              class="shrink-0 text-diff-addition"
            >
              +{{ selectedFile.additions }}
            </span>
            <span
              v-if="selectedFile.deletions !== null"
              class="shrink-0 text-diff-deletion"
            >
              −{{ selectedFile.deletions }}
            </span>
            <GcButton unstyled
              v-if="hunks.length > 0"
              type="button"
              class="diff-hunk-bulk ml-auto shrink-0"
              @click="toggleAllHunks"
            >
              {{ hunkBulkLabel }}
            </GcButton>
          </header>
          <p
            v-if="selectedFile.binary"
            class="p-gc-12 text-gc-13 text-tx3"
          >
            {{ REVIEW_DIFF_COPY.binary }}
          </p>
          <p
            v-else-if="selectedFile.patch === null && localDiff?.path !== selectedFile.path && !localDiffLoading"
            class="p-gc-12 text-gc-13 text-tx3"
          >
            {{ linkedRepositoryPath && localDiffFailedPath === selectedFile.path
              ? REVIEW_DIFF_COPY.localPatchUnavailable : REVIEW_DIFF_COPY.patchUnavailable }}
          </p>
          <p
            v-else-if="hunks.length === 0 && !localDiffLoading"
            class="p-gc-12 text-gc-13 text-tx3"
          >
            {{ REVIEW_DIFF_COPY.noHunks }}
          </p>
          <GcDependencyDiffInsights
            v-else
            :context="dependencyContext"
          >
            <template #default="{ decorations, interact }">
              <div class="flex min-w-0 flex-col gap-gc-8 p-gc-8">
                <details
                  v-for="(hunk, index) in hunks"
                  :key="index"
                  :open="isHunkOpen(index)"
                  class="min-w-0 rounded-gc-6 border border-bd"
                  @toggle="onHunkToggle(index, $event)"
                >
                  <summary
                    :ref="instance => setHunkSummaryRef(instance, index)"
                    class="diff-hunk-summary cursor-pointer select-none truncate rounded-t-gc-6 bg-elev px-gc-8 font-mono text-gc-11 text-tx2 focus-visible:outline focus-visible:outline-ac"
                    @click="activeHunkIndex = index"
                  >
                    {{ REVIEW_DIFF_COPY.hunkSummary(index + 1, hunks.length) }}
                  </summary>
                  <GcDiffHunk
                    v-if="isHunkOpen(index)"
                    :hunk="hunk"
                    :decorations="decorations"
                    :mode="diffMode"
                    :selected-anchor="currentAnchor"
                    :bounded="!hunkContainsActiveLine(hunk)"
                    :active-line="hunkContainsActiveLine(hunk) ? commentingLine : null"
                    @dependency-interaction="interact"
                  >
                    <template
                      v-if="reviewTabId && baseOid && headOid"
                      #line-affordance="{ line, side }"
                    >
                      <GcButton unstyled
                        v-if="line && selectedFile && (side !== 'old' || line.origin !== 'context') && commentAffordanceLabel(selectedFile.path, line)"
                        type="button"
                        class="line-comment-affordance"
                        :aria-disabled="commentActionsDisabled ? 'true' : undefined"
                        :aria-label="commentAffordanceLabel(selectedFile.path, line)"
                        @click="openComposer(line, $event)"
                      >
                        {{ REVIEW_DIFF_COPY.addCommentGlyph }}
                      </GcButton>
                    </template>
                    <template
                      v-if="reviewTabId && baseOid && headOid"
                      #line-actions="{ line }"
                    >
                      <div
                        v-if="line && selectedFile && lineHasExpandedContent(selectedFile.path, line)"
                        class="rv-line-actions rv-line-actions--expanded"
                      >
                        <GcPrCommentThread
                          v-if="publishedThreadFor(selectedFile.path, line).length > 0"
                          :comments="publishedThreadFor(selectedFile.path, line).map(toReviewThreadComment)"
                          :pr-author="prAuthor ?? ''"
                          :resolved="publishedThreadFor(selectedFile.path, line).some(comment => comment.resolved === true)"
                          resolve-disabled
                          :reply-disabled="commentActionsDisabled"
                          :replying="replyingKey === lineKey(line)"
                          @start-reply="openReply(line)"
                          @cancel-reply="closeReply"
                          @reply="body => saveSelectedLineComment(line, body)"
                        />
                        <ul
                          v-if="commentsFor(selectedFile.path, line).length > 0"
                          class="rv-line-comments"
                        >
                          <li
                            v-for="comment in commentsFor(selectedFile.path, line)"
                            :key="comment.id"
                          >
                            <GcPrCommentComposer
                              v-if="editingCommentId === comment.id"
                              :initial-body="comment.body"
                              :saved-body="comment.body"
                              :saving="draftsSaving"
                              :save-label="draftCopy.saveDraft"
                              :disabled="commentActionsDisabled"
                              @save="body => saveEditComment(comment.id, body)"
                              @cancel="cancelEditComment"
                            />
                            <template v-else>
                              <span class="rv-line-comment-pending">
                                {{ draftCopy.pending }}
                              </span>
                              <div
                                class="rv-line-comment-body"
                                v-html="renderSafeMarkdown(comment.body)"
                              />
                              <GcButton unstyled
                                type="button"
                                :disabled="commentActionsDisabled"
                                @click="startEditComment(comment.id)"
                              >
                                {{ draftCopy.editComment }}
                              </GcButton>
                              <GcButton unstyled
                                type="button"
                                :disabled="commentActionsDisabled"
                                @click="void removeLineComment(comment.id)"
                              >
                                {{ draftCopy.removeDraftComment }}
                              </GcButton>
                            </template>
                          </li>
                        </ul>
                        <GcPrCommentComposer
                          v-if="activeComposerMatches(line)"
                          :ref="setLineComposerRef"
                          inline
                          :initial-body="composerBody(selectedFile.path, line)"
                          :context-label="commentLineLabel(line)"
                          :context-path="selectedFile.path"
                          :status-label="draftsSaving ? draftCopy.saving : (draftRecord?.syncState === 'saved' ? draftCopy.saved : undefined)"
                          :saving="draftsSaving"
                          :save-label="draftCopy.addComment"
                          :disabled="commentActionsDisabled"
                          @save="saveActiveLineComment"
                          @update:body="setComposerBody(selectedFile.path, line, $event)"
                          @cancel="discardComposer"
                        />
                      </div>
                    </template>
                  </GcDiffHunk>
                </details>
              </div>
            </template>
          </GcDependencyDiffInsights>
        </template>
        <p
          v-else
          class="p-gc-12 text-gc-13 text-tx3"
        >
          {{ REVIEW_DIFF_COPY.selectFile }}
        </p>
      </GcIsland>
    </div>
  </section>
</template>

<style scoped>
.diff-viewer { display: flex; min-width: 0; min-height: 0; flex: 1; flex-direction: column; gap: var(--gc-size-8); color: var(--gc-tx); }
.diff-toolbar { display: flex; flex: none; flex-wrap: wrap; align-items: center; gap: var(--gc-size-6); min-height: var(--gc-size-34); border-bottom: var(--gc-size-1) solid var(--gc-bd); padding-bottom: var(--gc-size-6); }
.diff-layout { display: grid; min-width: 0; min-height: 0; flex: 1; grid-template-columns: minmax(var(--gc-size-180), 18rem) minmax(0, 1fr); gap: var(--gc-size-8); }
.diff-pane { display: flex; min-width: 0; min-height: 0; flex: 1; flex-direction: column; overflow-y: auto; }
.diff-file-header { position: sticky; top: 0; z-index: 3; height: var(--diff-file-header-height); flex: none; background: var(--gc-panel); }
.diff-hunk-bulk { flex: none; border-radius: var(--gc-size-6); padding: 0 var(--gc-size-6); color: var(--gc-tx3); }
.diff-hunk-bulk:hover, .diff-hunk-bulk:focus-visible { background: var(--gc-elev2); color: var(--gc-tx); outline: var(--gc-size-1) solid var(--gc-ac); }
.diff-hunk-summary { position: sticky; top: var(--diff-file-header-height); z-index: 2; height: var(--diff-hunk-summary-height); line-height: var(--diff-hunk-summary-height); }
.rv-line-actions { font-size: var(--gc-size-12); }
.rv-line-actions--expanded { display: grid; gap: var(--gc-size-4); padding: var(--gc-size-4) 0 var(--gc-size-6) var(--gc-review-gutter-width, var(--gc-size-56)); }
.rv-line-comments { display: grid; gap: var(--gc-size-4); }
.rv-line-comments li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); padding: var(--gc-size-4) var(--gc-size-8); }
.rv-line-comment-pending { font-size: var(--gc-size-10); padding: var(--gc-size-1) var(--gc-size-6); border-radius: var(--gc-size-14); background: var(--gc-ac); color: var(--gc-bg); }
.rv-line-comment-body { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.rv-line-comments button { text-decoration: underline; }
@media (max-width: 760px) {
  .diff-layout { grid-template-columns: 1fr; grid-template-rows: minmax(var(--gc-size-96), 25%) minmax(0, 1fr); }
  .diff-toolbar > div:last-child { width: 100%; margin-left: 0; }
}
</style>
