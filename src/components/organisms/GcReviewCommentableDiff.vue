<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, ref, watch } from 'vue'
import type { ComponentPublicInstance } from 'vue'

import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'
import GcDependencyDiffInsights from '@/components/organisms/GcDependencyDiffInsights.vue'
import GcDiffLayoutSetting from '@/components/organisms/GcDiffLayoutSetting.vue'
import type { CanvasRect } from '@/composables/useCanvasViewport'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcReviewLineComment from '@/components/organisms/GcReviewLineComment.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import { toReviewThreadComment } from '@/composables/useReviewThreadComments'
import { useReviewLineComments } from '@/composables/useReviewLineComments'
import { scopeHunksToChangedRanges } from '@/composables/useReviewSectionHunks'
import { REVIEW_CANVAS_ICONS } from '@/constants/reviewAnalysis'
import { REVIEW_SCOPED_DIFF_COPY } from '@/constants/reviewDiff'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import { useSettingsStore } from '@/stores/settings'
import { useMessagesStore } from '@/stores/messages'
import type { DiffHunk, DiffLine, ProviderReviewComment, ReviewAnchor } from '@/types/generated/bindings'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  embeddedDependencyPane?: boolean
  dependencyVisibleRect?: CanvasRect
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
const settings = useSettingsStore()
const messages = useMessagesStore()
const wholeFileRevealed = ref(false)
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
  draftsSaving,
  commentActionsDisabled,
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
const disabledCommentTitle = computed(() => !commentActionsDisabled.value ? undefined
  : draftRecord.value?.syncState === 'resolving' ? draftCopy.resolvingTitle : draftCopy.localAnalysisTitle)
const activeLine = computed(() => commentingPath.value === props.path ? commentingLine.value : null)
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
</script>

<template>
  <div
    class="review-commentable-diff-shell"
  >
    <GcDiffLayoutSetting />
    <div
      v-if="hiddenHunkCount > 0"
      class="review-scoped-diff-notice"
      data-review-scoped-diff-notice
    >
      <span>{{ REVIEW_SCOPED_DIFF_COPY.hiddenHunks(hiddenHunkCount) }}</span>
      <GcButton
        size="text" variant="softLink" type="button"
        :aria-pressed="wholeFileRevealed"
        @click="wholeFileRevealed = !wholeFileRevealed"
      >{{ scopeToggleLabel }}</GcButton>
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
        :mode="settings.diffLayout"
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
          <GcButton size="iconSmall" variant="muted"
            v-if="(side !== 'old' || line.origin !== 'context') && commentAffordanceLabel(path, line)"
            type="button"
            class="line-comment-affordance"
            :aria-disabled="commentActionsDisabled ? 'true' : undefined"
            :title="disabledCommentTitle"
            :aria-description="disabledCommentTitle"
            :aria-label="commentAffordanceLabel(path, line)"
            @click="onAffordanceClick(line, $event)"
          >
            <GcIcon
              :name="REVIEW_CANVAS_ICONS.comment"
              size="chip"
            />
          </GcButton>
        </template>
        <template
          v-if="commentingEnabled"
          #line-actions="{ line }"
        >
          <GcReviewLineComment
            v-if="line && lineHasExpandedContent(path, line)"
            :ref="activeComposerMatches(line) ? setLineComposerRef : undefined"
            :path="path"
            :line="line"
            :thread="publishedThreadFor(path, line).map(toReviewThreadComment)"
            :drafts="commentsFor(path, line)"
            :pr-author="prAuthor"
            :resolved="publishedThreadFor(path, line).some(comment => comment.resolved === true)"
            :replying="replyingKey === lineComments.lineKey(line)"
            :editing-comment-id="editingCommentId"
            :active-composer="activeComposerMatches(line)"
            :composer-body="composerBody(path, line)"
            :context-label="commentLineLabel(line)"
            :status-label="composerStatusLabel"
            :saving="draftsSaving"
            :disabled="commentActionsDisabled"
            button-size="content"
            button-variant="ghost"
            :flush-inline-margin="true"
            @start-reply="openReply(line)"
            @cancel-reply="closeReply"
            @reply="body => saveReply(line, body)"
            @save-edit="saveEditComment"
            @cancel-edit="cancelEditComment"
            @start-edit="startEditComment"
            @remove="commentId => void removeLineComment(commentId)"
            @save="saveActiveComposerComment"
            @update-body="setComposerBody(path, line, $event)"
            @cancel="discardComposer"
          />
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
</style>
