<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { ComponentPublicInstance } from 'vue'

import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'
import GcDependencyDiffInsights from '@/components/molecules/GcDependencyDiffInsights.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import type { ReviewCanvasRect } from '@/composables/useReviewCanvasViewport'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcPrCommentComposer from '@/components/molecules/GcPrCommentComposer.vue'
import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { toReviewThreadComment } from '@/composables/useReviewThreadComments'
import { useReviewLineComments } from '@/composables/useReviewLineComments'
import { scopeHunksToChangedRanges } from '@/composables/useReviewSectionHunks'
import { REVIEW_CANVAS_ICONS } from '@/constants/reviewAnalysis'
import { REVIEW_DIFF_COPY, REVIEW_DIFF_MODE_OPTIONS, REVIEW_DIFF_SPLIT_MIN_WIDTH_PX, REVIEW_SCOPED_DIFF_COPY } from '@/constants/reviewDiff'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import { useReviewDiffPreferencesStore } from '@/stores/reviewDiffPreferences'
import { useMessagesStore } from '@/stores/messages'
import type { DiffHunk, DiffLine, ProviderReviewComment, ReviewAnchor } from '@/types/generated/bindings'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  embeddedDependencyPane?: boolean
  dependencyVisibleRect?: ReviewCanvasRect
  hunks: readonly DiffHunk[]
  changedRanges?: readonly ReviewAnchor[]
  path: string
  bounded?: boolean
  contextKey?: string
  selectedAnchor?: ReviewAnchor | null
  reviewTabId?: string | null
  baseOid?: string | null
  headOid?: string | null
  comments?: readonly ProviderReviewComment[]
  prAuthor?: string
  localAnalysisMode?: boolean
}>(), {
  changedRanges: () => [],
  bounded: false,
  contextKey: '',
  selectedAnchor: null,
  reviewTabId: null,
  baseOid: null,
  headOid: null,
  comments: () => [],
  prAuthor: '',
  localAnalysisMode: false,
})

const emit = defineEmits<{ dependencyDetails: [anchor: HTMLElement | null] }>()
const preferences = useReviewDiffPreferencesStore()
const messages = useMessagesStore()
const wholeFileRevealed = ref(false)
const shellRef = ref<HTMLElement | null>(null)
const shellWidth = ref(Number.POSITIVE_INFINITY)
const splitFits = computed(() => shellWidth.value >= REVIEW_DIFF_SPLIT_MIN_WIDTH_PX)
const mode = computed(() => splitFits.value ? preferences.mode : 'unified')
let shellObserver: ResizeObserver | null = null
onMounted(() => {
  const shell = shellRef.value
  if (shell === null || typeof ResizeObserver !== 'function') return
  shellWidth.value = shell.clientWidth
  shellObserver = new ResizeObserver(() => { shellWidth.value = shell.clientWidth })
  shellObserver.observe(shell)
})
onBeforeUnmount(() => shellObserver?.disconnect())
watch(() => [props.contextKey, props.path], () => { wholeFileRevealed.value = false })
const scoped = computed(() => scopeHunksToChangedRanges(props.hunks, props.changedRanges))
const renderedHunks = computed(() => wholeFileRevealed.value ? props.hunks : scoped.value.visible)
const hiddenHunkCount = computed(() => scoped.value.hiddenCount)
const scopeToggleLabel = computed(() => wholeFileRevealed.value
  ? REVIEW_SCOPED_DIFF_COPY.restrict
  : REVIEW_SCOPED_DIFF_COPY.reveal)
const dependencyContext = computed<DependencyDiffContext>(() => ({
  repoPath: null, reviewTabId: props.reviewTabId,
  headRevision: props.headOid, baseRevision: props.baseOid,
  path: props.path, hunks: renderedHunks.value, surface: 'pr',
}))
const lineComposer = ref<{ focus: () => void } | null>(null)
const lineComments = useReviewLineComments({
  reviewTabId: () => props.reviewTabId,
  baseOid: () => props.baseOid,
  headOid: () => props.headOid,
  comments: () => props.comments,
  prAuthor: () => props.prAuthor,
  localAnalysisMode: () => props.localAnalysisMode && props.reviewTabId === null,
})
const {
  commentingLine,
  commentingPath,
  replyingKey,
  editingCommentId,
  actionError,
  draftRecord,
  draftsUnavailable,
  draftsSaving,
  draftLocked,
  commentActionsDisabled,
  lineKey,
  commentLineLabel,
  commentAffordanceLabel,
  commentActionTitle,
  commentsFor,
  publishedThreadFor,
  lineHasExpandedContent,
  discardComposer,
  composerBody,
  setComposerBody,
  openReply,
  closeReply,
  saveActiveComposerComment,
  removeLineComment,
  startEditComment,
  cancelEditComment,
  saveEditComment,
} = lineComments
watch(actionError, failure => {
  if (failure) messages.add({ key: `${props.reviewTabId}:${props.path}:${failure}`, severity: 'error',
    source: draftCopy.addComment, text: failure, detail: props.path })
})

const commentingEnabled = computed(() => props.reviewTabId !== null && props.baseOid !== null && props.headOid !== null)
const activeLine = computed(() => commentingPath.value === props.path ? commentingLine.value : null)
const replyDisabledReason = computed(() => draftsUnavailable.value
  ? draftRecord.value?.error ?? draftCopy.unavailable
  : draftCopy.unconfirmedTitle)
const editDisabledReason = computed(() => draftsUnavailable.value
  ? draftRecord.value?.error ?? draftCopy.unavailable
  : draftLocked.value ? draftCopy.unconfirmedTitle : undefined)
const composerStatusLabel = computed(() => draftsSaving.value
  ? draftCopy.saving
  : draftRecord.value?.syncState === 'saved' ? draftCopy.saved : undefined)

function setLineComposerRef(instance: Element | ComponentPublicInstance | null): void {
  lineComposer.value = instance as unknown as { focus: () => void } | null
}
function onAffordanceClick(line: DiffLine, event: MouseEvent): void {
  if (commentActionsDisabled.value) return
  lineComments.openComposer(
    props.path,
    line,
    event.currentTarget instanceof HTMLElement ? event.currentTarget : null,
    () => lineComposer.value?.focus(),
  )
}
function activeComposerMatches(line: DiffLine): boolean {
  return lineComments.activeComposerMatches(props.path, line)
}
function saveReply(line: DiffLine, body: string): void {
  void lineComments.saveLineComment(props.path, line, body)
}
function publishedResolved(line: DiffLine): boolean {
  return publishedThreadFor(props.path, line).some((comment) => comment.resolved === true)
}
</script>

<template>
  <div
    ref="shellRef"
    class="review-commentable-diff-shell"
  >
    <GcSettingsSegmented
      v-if="splitFits"
      :label="REVIEW_DIFF_COPY.viewMode"
      :model-value="preferences.mode"
      :options="REVIEW_DIFF_MODE_OPTIONS"
      @update:model-value="preferences.setMode($event)"
    />
    <div
      v-if="hiddenHunkCount > 0"
      class="review-scoped-diff-notice"
      data-review-scoped-diff-notice
    >
      <span>{{ REVIEW_SCOPED_DIFF_COPY.hiddenHunks(hiddenHunkCount) }}</span>
      <button
        type="button"
        class="review-scoped-diff-toggle"
        :aria-pressed="wholeFileRevealed"
        @click="wholeFileRevealed = !wholeFileRevealed"
      >{{ scopeToggleLabel }}</button>
    </div>
    <GcDependencyDiffInsights
      :context="dependencyContext"
      :visible-rect="dependencyVisibleRect"
      :embedded-pane="embeddedDependencyPane"
      @details="emit('dependencyDetails', $event)"
    >
      <template #default="{ decorations, interact }">
      <GcVirtualDiff
        v-bind="$attrs"
        class="review-commentable-diff"
        :hunks="renderedHunks"
        :decorations="decorations"
        :mode="mode"
        :bounded="bounded"
        :context-key="contextKey"
        :selected-anchor="selectedAnchor"
        :active-line="activeLine"
        @dependency-interaction="interact"
      >
        <template
          v-if="commentingEnabled"
          #line-affordance="{ line, side }"
        >
          <button
            v-if="(side !== 'old' || line.origin !== 'context') && commentAffordanceLabel(path, line)"
            type="button"
            class="line-comment-affordance"
            :aria-disabled="commentActionsDisabled ? 'true' : undefined"
            :aria-label="commentAffordanceLabel(path, line)"
            :aria-description="commentActionsDisabled ? commentActionTitle() : undefined"
            :title="commentActionTitle()"
            @click="onAffordanceClick(line, $event)"
          >
            <GcIcon
              :name="REVIEW_CANVAS_ICONS.comment"
              size="chip"
            />
          </button>
        </template>
        <template
          v-if="commentingEnabled"
          #line-actions="{ line }"
        >
          <div
            v-if="line && lineHasExpandedContent(path, line)"
            class="rv-line-actions rv-line-actions--expanded"
          >
            <GcPrCommentThread
              v-if="publishedThreadFor(path, line).length > 0"
              :comments="publishedThreadFor(path, line).map(toReviewThreadComment)"
              :pr-author="prAuthor"
              :resolved="publishedResolved(line)"
              resolve-disabled
              :resolve-disabled-reason="draftCopy.resolveUnsupported"
              :reply-disabled="commentActionsDisabled"
              :reply-disabled-reason="replyDisabledReason"
              :replying="replyingKey === lineKey(line)"
              @start-reply="openReply(line)"
              @cancel-reply="closeReply"
              @reply="body => saveReply(line, body)"
            />
            <ul
              v-if="commentsFor(path, line).length > 0"
              class="rv-line-comments"
            >
              <li
                v-for="comment in commentsFor(path, line)"
                :key="comment.id"
              >
                <GcPrCommentComposer
                  v-if="editingCommentId === comment.id"
                  :initial-body="comment.body"
                  :saved-body="comment.body"
                  :saving="draftsSaving"
                  :save-label="draftCopy.saveDraft"
                  :disabled="commentActionsDisabled"
                  :disabled-reason="editDisabledReason"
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
                  <button
                    type="button"
                    :disabled="commentActionsDisabled"
                    @click="startEditComment(comment.id)"
                  >
                    {{ draftCopy.editComment }}
                  </button>
                  <button
                    type="button"
                    :disabled="commentActionsDisabled"
                    @click="void removeLineComment(comment.id)"
                  >
                    {{ draftCopy.removeDraftComment }}
                  </button>
                </template>
              </li>
            </ul>
            <GcPrCommentComposer
              v-if="activeComposerMatches(line)"
              :ref="setLineComposerRef"
              inline
              :initial-body="composerBody(path, line)"
              :context-label="commentLineLabel(line)"
              :context-path="path"
              :status-label="composerStatusLabel"
              :saving="draftsSaving"
              :save-label="draftCopy.addComment"
              :disabled="commentActionsDisabled"
              :disabled-reason="commentActionTitle()"
              @save="saveActiveComposerComment"
              @update:body="setComposerBody(path, line, $event)"
              @cancel="discardComposer"
            />
          </div>
        </template>
      </GcVirtualDiff>
      </template>
    </GcDependencyDiffInsights>
  </div>
</template>

<style scoped>
.review-commentable-diff-shell { display: grid; flex: none; min-height: 0; gap: var(--gc-size-6); }
.review-scoped-diff-notice {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--gc-size-8);
  color: var(--gc-tx3);
  font-size: var(--gc-size-11);
}
.review-scoped-diff-toggle { color: var(--gc-ac2); text-decoration: underline; }
.rv-line-actions { font-size: var(--gc-size-12); }
.rv-line-actions--expanded {
  display: grid;
  gap: var(--gc-size-4);
  padding: var(--gc-size-4) 0 var(--gc-size-6) var(--gc-review-gutter-width);
}
.rv-line-actions--expanded :deep(.rv-composer--inline) { margin-left: 0; }
.rv-line-comments { display: grid; gap: var(--gc-size-4); }
.rv-line-comments li {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--gc-size-8);
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-6);
  padding: var(--gc-size-4) var(--gc-size-8);
}
.rv-line-comment-pending {
  font-size: var(--gc-size-10);
  padding: var(--gc-size-1) var(--gc-size-6);
  border-radius: var(--gc-size-14);
  background: var(--gc-ac);
  color: var(--gc-bg);
}
.rv-line-comment-body { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.rv-line-comments button { text-decoration: underline; }
.line-comment-affordance { display: inline-flex; align-items: center; justify-content: center; }
</style>
