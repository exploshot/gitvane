<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { MAX_REVIEW_SUMMARY_BYTES, REVIEW_DRAFT_COPY as copy, REVIEW_DRAFT_VERDICT_OPTIONS } from '@/constants/reviewDrafts'
import type { PendingCommentSummary, SelectableVerdict } from '@/constants/reviewDrafts'

const props = withDefaults(defineProps<{
  open: boolean
  comments: readonly PendingCommentSummary[]
  submitting?: boolean
  submitError?: string | null
}>(), { submitting: false, submitError: null })
const emit = defineEmits<{ close: []; submit: [verdict: SelectableVerdict, summary: string] }>()

const verdict = ref<SelectableVerdict>('commented')
const summary = ref('')

watch(() => props.open, (open) => {
  if (!open) return
  verdict.value = 'commented'
  summary.value = ''
})

const pendingSummaryLabel = computed(() => (
  props.comments.length > 0 ? copy.pendingComments(props.comments.length) : copy.noPendingComments
))
const summaryTooLong = computed(() => new TextEncoder().encode(summary.value).byteLength > MAX_REVIEW_SUMMARY_BYTES)

function updateSummary(event: Event): void {
  const textarea = event.target as HTMLTextAreaElement
  let byteLength = 0
  const characters: string[] = []
  for (const character of textarea.value) {
    const firstCodeUnit = character.charCodeAt(0)
    const characterBytes = character.length === 2
      ? 4
      : firstCodeUnit <= 0x7f ? 1 : firstCodeUnit <= 0x7ff ? 2 : 3
    if (byteLength + characterBytes > MAX_REVIEW_SUMMARY_BYTES) break
    characters.push(character)
    byteLength += characterBytes
  }
  const bounded = characters.join('')
  textarea.value = bounded
  summary.value = bounded
}

function submit(): void {
  if (props.submitting || summaryTooLong.value) return
  emit('submit', verdict.value, summary.value)
}
</script>

<template>
  <GcModal :open="open" :title="copy.finishReviewTitle" @close="emit('close')">
    <div class="rv-finish" data-ui="pr-finish-review-modal">
      <fieldset class="rv-finish-verdict">
        <legend>{{ copy.verdictLegend }}</legend>
        <label v-for="option in REVIEW_DRAFT_VERDICT_OPTIONS" :key="option.value" class="rv-finish-verdict-option">
          <input v-model="verdict" type="radio" name="rv-finish-verdict" :value="option.value">
          {{ option.label }}
        </label>
      </fieldset>
      <label class="rv-finish-summary">
        <span>{{ copy.summaryLabel }}</span>
        <textarea :value="summary" :maxlength="MAX_REVIEW_SUMMARY_BYTES" rows="4" :placeholder="copy.summaryPlaceholder" :disabled="submitting" @input="updateSummary" />
      </label>
      <p v-if="summaryTooLong" class="rv-finish-error" role="alert" data-ui="pr-finish-review-modal.summary-error">{{ copy.summaryTooLong }}</p>
      <div class="rv-finish-pending">
        <h3>{{ copy.pendingCommentsHeading }}</h3>
        <p class="rv-finish-pending-summary">{{ pendingSummaryLabel }}</p>
        <ul v-if="comments.length > 0" class="rv-finish-pending-list">
          <li v-for="comment in comments" :key="comment.id">
            <span class="rv-finish-pending-location">{{ comment.path }}:{{ comment.line }}</span>
            <div class="rv-finish-pending-body" v-html="renderSafeMarkdown(comment.body)" />
          </li>
        </ul>
      </div>
      <p v-if="submitError" class="rv-finish-error" role="alert">{{ submitError }}</p>
      <div class="rv-finish-actions">
        <GcButton :disabled="submitting" @click="emit('close')">{{ copy.cancel }}</GcButton>
        <GcButton variant="primary" :disabled="submitting || summaryTooLong" @click="submit">{{ submitting ? copy.submitting : copy.submit }}</GcButton>
      </div>
    </div>
  </GcModal>
</template>

<style scoped>
.rv-finish { display: grid; gap: var(--gc-size-12); min-width: min(420px, 80vw); font-size: 13px; }
.rv-finish-verdict { display: grid; gap: 6px; border: 1px solid var(--gc-bd); border-radius: 6px; padding: 8px; }
.rv-finish-verdict legend { font-size: 11px; color: var(--gc-tx3); padding: 0 4px; }
.rv-finish-verdict-option { display: flex; align-items: center; gap: 6px; }
.rv-finish-summary { display: grid; gap: 4px; }
.rv-finish-summary span { font-size: 11px; color: var(--gc-tx3); }
.rv-finish-summary textarea { resize: vertical; min-height: 72px; background: var(--gc-bg); border: 1px solid var(--gc-bd); border-radius: 6px; padding: 8px; color: var(--gc-tx); font-family: inherit; font-size: 13px; }
.rv-finish-pending h3 { font-size: 12px; font-weight: 600; margin-bottom: 4px; }
.rv-finish-pending-summary { color: var(--gc-tx3); font-size: 12px; }
.rv-finish-pending-list { display: grid; gap: 8px; max-height: 220px; overflow: auto; }
.rv-finish-pending-list li { border: 1px solid var(--gc-bd); border-radius: 6px; padding: 6px 8px; }
.rv-finish-pending-location { font-size: 11px; color: var(--gc-tx3); }
.rv-finish-pending-body { margin-top: 2px; overflow-wrap: anywhere; }
.rv-finish-pending-body :deep(p) { white-space: pre-wrap; }
.rv-finish-error { color: var(--gc-danger, #e5484d); font-size: 12px; }
.rv-finish-actions { display: flex; justify-content: flex-end; gap: 8px; }
</style>
