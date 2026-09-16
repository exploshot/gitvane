<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcPrCommentComposer from '@/components/molecules/GcPrCommentComposer.vue'
import { relativeLong } from '@/composables/useRelativeTime'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { REVIEW_DRAFT_COPY as copy } from '@/constants/reviewDrafts'
import type { ReviewThreadComment } from '@/constants/reviewDrafts'

const props = defineProps<{
  comments: readonly ReviewThreadComment[]
  prAuthor: string
  resolved: boolean
  replying?: boolean
  resolveDisabled?: boolean
  resolveDisabledReason?: string
  replyDisabled?: boolean
  replyDisabledReason?: string
}>()
const emit = defineEmits<{ resolve: []; reopen: []; reply: [body: string]; startReply: []; cancelReply: []; deleteComment: [id: string] }>()

function isAuthor(author: string): boolean {
  return author === props.prAuthor
}
function badge(author: string): string {
  return isAuthor(author) ? copy.author : copy.reviewer
}
function rendered(body: string): string {
  return renderSafeMarkdown(body)
}
function submitReply(body: string): void {
  emit('reply', body)
}
function toggleResolved(): void {
  if (props.resolved) {
    emit('reopen')
    return
  }
  emit('resolve')
}

const statusLabel = computed(() => (props.resolved ? copy.resolved : copy.open))
</script>

<template>
  <div class="rv-thread" data-ui="pr-comment-thread">
    <div class="rv-thread-header">
      <span class="rv-thread-status" :class="{ resolved }">{{ statusLabel }}</span>
      <GcButton size="row" :disabled="resolveDisabled" :title="resolveDisabled ? resolveDisabledReason : undefined" @click="toggleResolved">{{ resolved ? copy.reopen : copy.resolve }}</GcButton>
    </div>
    <article v-for="comment in comments" :key="comment.id" class="rv-thread-comment">
      <header>
        <strong>{{ comment.author }}</strong>
        <span class="rv-thread-role">{{ badge(comment.author) }}</span>
        <span v-if="comment.pending" class="rv-thread-pending">{{ copy.pending }}</span>
        <time v-if="comment.createdAtSeconds !== null">{{ relativeLong(comment.createdAtSeconds, Date.now()) }}</time>
        <button v-if="comment.pending" type="button" class="rv-thread-delete" @click="emit('deleteComment', comment.id)">{{ copy.cancel }}</button>
      </header>
      <div class="rv-thread-body" v-html="rendered(comment.body)" />
    </article>
    <GcPrCommentComposer v-if="replying" :save-label="copy.reply" :disabled="replyDisabled" :disabled-reason="replyDisabledReason" @save="submitReply" @cancel="emit('cancelReply')" />
    <GcButton v-else size="row" class="rv-thread-reply-trigger" :disabled="replyDisabled" :title="replyDisabled ? replyDisabledReason : undefined" @click="emit('startReply')">{{ copy.reply }}</GcButton>
  </div>
</template>

<style scoped>
.rv-thread { display: grid; gap: 10px; padding: 12px; border: 1px solid var(--gc-bd); border-radius: 8px; background: var(--gc-panel); font-size: 13px; }
.rv-thread-header { display: flex; align-items: center; justify-content: space-between; }
.rv-thread-status { font-size: 11px; padding: 2px 8px; border-radius: 999px; background: var(--gc-elev2); color: var(--gc-tx3); }
.rv-thread-status.resolved { color: var(--gc-green, var(--gc-ac)); }
.rv-thread-comment header { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; font-size: 11px; color: var(--gc-tx3); }
.rv-thread-role { padding: 1px 6px; border-radius: 999px; background: var(--gc-elev2); }
.rv-thread-pending { padding: 1px 6px; border-radius: 999px; background: var(--gc-ac); color: var(--gc-bg); }
.rv-thread-delete { margin-left: auto; text-decoration: underline; }
.rv-thread-body { margin-top: 4px; overflow-wrap: anywhere; }
.rv-thread-body :deep(p) { white-space: pre-wrap; }
.rv-thread-body :deep(code) { background: var(--gc-elev2); padding: 0 4px; border-radius: 3px; }
.rv-thread-reply-trigger { align-self: flex-start; }
</style>
