<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcRadio from '@/components/atoms/GcRadio.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { MAX_REVIEW_SUMMARY_BYTES, REVIEW_DRAFT_COPY as copy, REVIEW_DRAFT_VERDICT_OPTIONS } from '@/constants/reviewDrafts'
import type { PendingCommentSummary, SelectableVerdict } from '@/constants/reviewDrafts'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

const props = withDefaults(defineProps<{
  open: boolean
  comments: readonly PendingCommentSummary[]
  submitting?: boolean
}>(), { submitting: false })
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
const tasks = useBackgroundTasksStore()
watch(summaryTooLong, invalid => {
  if (invalid) tasks.recordFailure({ kind: 'component-progress', subject: copy.finishReviewTitle,
    identityKey: 'summary' }, copy.summaryTooLong, null, true)
})
const TRAILING_HIGH_SURROGATE = /[\uD800-\uDBFF]$/u

function updateSummary(event: Event): void {
  const textarea = event.target as HTMLTextAreaElement
  let bounded = textarea.value.slice(0, MAX_REVIEW_SUMMARY_BYTES)
  if (TRAILING_HIGH_SURROGATE.test(bounded)) bounded = bounded.slice(0, -1)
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
          <GcRadio name="rv-finish-verdict" :value="option.value" :checked="verdict === option.value" @change="verdict = option.value" />
          {{ option.label }}
        </label>
      </fieldset>
      <label class="rv-finish-summary">
        <span>{{ copy.summaryLabel }}</span>
        <GcTextarea :value="summary" :maxlength="MAX_REVIEW_SUMMARY_BYTES" rows="4" :placeholder="copy.summaryPlaceholder" :disabled="submitting" @input="updateSummary" />
      </label>

      <div class="rv-finish-pending">
        <GcSectionHeader variant="eyebrow" as="h3" :title="copy.pendingCommentsHeading" class="mb-gc-4" />
        <p class="rv-finish-pending-summary">{{ pendingSummaryLabel }}</p>
        <ul v-if="comments.length > 0" class="rv-finish-pending-list">
          <li v-for="comment in comments" :key="comment.id">
            <span class="rv-finish-pending-location">{{ comment.path }}:{{ comment.line }}</span>
            <div class="rv-finish-pending-body" v-html="renderSafeMarkdown(comment.body)" />
          </li>
        </ul>
      </div>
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
.rv-finish-pending-summary { color: var(--gc-tx3); font-size: 12px; }
.rv-finish-pending-list { display: grid; gap: 8px; max-height: 220px; overflow: auto; }
.rv-finish-pending-list li { border: 1px solid var(--gc-bd); border-radius: 6px; padding: 6px 8px; }
.rv-finish-pending-location { font-size: 11px; color: var(--gc-tx3); }
.rv-finish-pending-body { margin-top: 2px; overflow-wrap: anywhere; }
.rv-finish-pending-body :deep(p) { white-space: pre-wrap; }
.rv-finish-error { color: var(--gc-danger, #e5484d); font-size: 12px; }
.rv-finish-actions { display: flex; justify-content: flex-end; gap: 8px; }
</style>
