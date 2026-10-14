<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcPrCommentComposer from '@/components/molecules/GcPrCommentComposer.vue'
import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import type { ReviewThreadComment } from '@/constants/reviewDrafts'
import type { DiffLine, DraftCommentDto } from '@/types/generated/bindings'
import type { ReviewSessionComment } from '@/stores/reviewDrafts'
import { ref } from 'vue'
import type { ComponentPublicInstance } from 'vue'

type PendingLineComment = DraftCommentDto | ReviewSessionComment

const props = defineProps<{
  path: string
  line: DiffLine
  thread: readonly ReviewThreadComment[]
  drafts: readonly PendingLineComment[]
  prAuthor: string
  resolved: boolean
  replying: boolean
  editingCommentId: string | null
  activeComposer: boolean
  composerBody: string
  contextLabel: string | undefined
  statusLabel: string | undefined
  saving: boolean
  disabled: boolean
  buttonSize: 'micro' | 'content'
  buttonVariant: 'link' | 'ghost'
  flushInlineMargin: boolean
}>()
const emit = defineEmits<{
  startReply: []
  cancelReply: []
  reply: [body: string]
  saveEdit: [commentId: string, body: string]
  cancelEdit: []
  startEdit: [commentId: string]
  remove: [commentId: string]
  save: [body: string]
  updateBody: [body: string]
  cancel: []
}>()

const composer = ref<{ focus: () => void } | null>(null)

function setComposerRef(instance: Element | ComponentPublicInstance | null): void {
  composer.value = instance as unknown as { focus: () => void } | null
}

function focus(): void {
  composer.value?.focus()
}

function onSaveEdit(commentId: string, body: string): void {
  emit('saveEdit', commentId, body)
}

defineExpose({ focus })
</script>

<template>
  <div class="rv-line-actions rv-line-actions--expanded" :class="{ 'rv-line-actions--flush': props.flushInlineMargin }">
    <GcPrCommentThread
      v-if="props.thread.length > 0"
      :comments="props.thread"
      :pr-author="props.prAuthor"
      :resolved="props.resolved"
      resolve-disabled
      :reply-disabled="props.disabled"
      :replying="props.replying"
      @start-reply="emit('startReply')"
      @cancel-reply="emit('cancelReply')"
      @reply="emit('reply', $event)"
    />
    <ul v-if="props.drafts.length > 0" class="rv-line-comments">
      <li v-for="comment in props.drafts" :key="comment.id">
        <GcPrCommentComposer
          v-if="props.editingCommentId === comment.id"
          :initial-body="comment.body"
          :saved-body="comment.body"
          :saving="props.saving"
          :save-label="draftCopy.saveDraft"
          :disabled="props.disabled"
          @save="onSaveEdit(comment.id, $event)"
          @cancel="emit('cancelEdit')"
        />
        <template v-else>
          <GcStatusPill tone="accent" :label="draftCopy.pending" />
          <div class="rv-line-comment-body" v-html="renderSafeMarkdown(comment.body)" />
          <GcButton
            :size="props.buttonSize"
            :variant="props.buttonVariant"
            type="button"
            :disabled="props.disabled"
            @click="emit('startEdit', comment.id)"
          >{{ draftCopy.editComment }}</GcButton>
          <GcButton
            :size="props.buttonSize"
            :variant="props.buttonVariant"
            type="button"
            :disabled="props.disabled"
            @click="emit('remove', comment.id)"
          >{{ draftCopy.removeDraftComment }}</GcButton>
        </template>
      </li>
    </ul>
    <GcPrCommentComposer
      v-if="props.activeComposer"
      :ref="setComposerRef"
      inline
      :flush-inline-margin="props.flushInlineMargin"
      :initial-body="props.composerBody"
      :context-label="props.contextLabel"
      :context-path="props.path"
      :status-label="props.statusLabel"
      :saving="props.saving"
      :save-label="draftCopy.addComment"
      :disabled="props.disabled"
      @save="emit('save', $event)"
      @update:body="emit('updateBody', $event)"
      @cancel="emit('cancel')"
    />
  </div>
</template>

<style scoped>
.rv-line-actions { font-size: var(--gc-size-12); }
.rv-line-actions--expanded { display: grid; gap: var(--gc-size-4); padding: var(--gc-size-4) 0 var(--gc-size-6) var(--gc-review-gutter-width, var(--gc-size-56)); }
.rv-line-comments { display: grid; gap: var(--gc-size-4); }
.rv-line-comments li { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); padding: var(--gc-size-4) var(--gc-size-8); }
.rv-line-comment-body { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.rv-line-comments button { text-decoration: underline; }
.rv-line-actions--flush { padding-left: var(--gc-review-gutter-width); }
</style>
