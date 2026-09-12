<script setup lang="ts">
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import { computed, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcPrDiffViewer from '@/components/organisms/GcPrDiffViewer.vue'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import type { ProviderKind, ProviderReviewAction, ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewSection } from '@/types/generated/bindings'

const props = defineProps<{ detail: ProviderReviewDetail; draft: string; action: ProviderReviewAction; kind: ProviderKind;
  busy: boolean; submitting: boolean; receipt: ProviderReviewReceipt | null;
  section?: 'files' | 'comments' | 'checks'; selectedPath?: string | null }>()
const emit = defineEmits<{ draft: [body: string]; action: [action: ProviderReviewAction]; more: [section: ProviderReviewSection]; submit: []; refresh: []; back: []; section: [value: 'files' | 'comments' | 'checks']; selectedPath: [value: string | null] }>()
const localSection = ref<'files' | 'comments' | 'checks'>('files')
const localPath = ref<string | null>(null)
const section = computed({ get: () => props.section ?? localSection.value, set: (value: 'files' | 'comments' | 'checks') => { localSection.value = value; emit('section', value) } })
const selectedPath = computed({ get: () => props.selectedPath === undefined ? localPath.value : props.selectedPath, set: (value: string | null) => { localPath.value = value; emit('selectedPath', value) } })
const reviewForm = ref<HTMLFormElement | null>(null)
function showSection(value: 'files' | 'comments' | 'checks'): void { section.value = value }
function focusReview(): void {
  reviewForm.value?.scrollIntoView({ block: 'nearest' })
  reviewForm.value?.querySelector('textarea')?.focus()
}
defineExpose({ showSection, focusReview })
const checks = computed(() => [...props.detail.checks.items, ...props.detail.statuses.items])
const approvalWithoutComment = computed(() => props.kind === 'gitLab' && props.action === 'approve')
const canSubmit = computed(() => !props.busy && !props.submitting && props.detail.request.state === 'open'
  && props.detail.actions.includes(props.action)
  && (props.receipt === null || props.receipt.confirmed)
  && (approvalWithoutComment.value ? props.draft.trim().length === 0 : props.draft.trim().length > 0))
const actionLabels: Record<ProviderReviewAction, string> = { comment: copy.comment, approve: copy.approve, requestChanges: copy.requestChanges }

function updateDraft(event: Event): void { if (event.target instanceof HTMLTextAreaElement) emit('draft', event.target.value) }
function updateAction(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const value = event.target.value
  const action = props.detail.actions.find((action) => action === value)
  if (action !== undefined) emit('action', action)
}
</script>

<template>
  <section class="provider-review">
    <header class="review-header">
      <div class="review-toolbar">
        <GcButton :disabled="submitting" @click="emit('back')">{{ copy.back }}</GcButton>
        <GcButton :disabled="busy || submitting" @click="emit('refresh')">{{ copy.refresh }}</GcButton>
        <a :href="detail.request.webUrl" target="_blank" rel="noopener noreferrer">{{ copy.openProvider }}</a>
      </div>
      <h2><span class="review-number">#{{ detail.request.number }}</span> {{ detail.request.title }}</h2>
      <p class="review-meta">{{ detail.request.author }} · {{ detail.request.sourceBranch }} → {{ detail.request.targetBranch }}
        <span v-if="detail.request.draft"> · {{ copy.draft }}</span><span v-if="detail.request.fromFork"> · {{ copy.fork }}</span>
      </p>
      <p class="review-head">{{ copy.head }} <code>{{ detail.request.headOid }}</code></p>
      <p v-if="detail.request.body" class="review-description"><GcIssueText :text="detail.request.body" /></p>
    </header>
    <div v-if="detail.diagnostics.length" class="review-diagnostics" role="status">
      <p>{{ copy.partial }}</p><ul><li v-for="diagnostic in detail.diagnostics" :key="diagnostic">{{ diagnostic }}</li></ul>
    </div>
    <nav class="review-tabs" :aria-label="copy.review">
      <button type="button" :class="{ active: section === 'files' }" @click="section = 'files'">{{ copy.files }} ({{ detail.files.items.length }})</button>
      <button type="button" :class="{ active: section === 'comments' }" @click="section = 'comments'">{{ copy.comments }} ({{ detail.comments.items.length }})</button>
      <button type="button" :class="{ active: section === 'checks' }" @click="section = 'checks'">{{ copy.checks }} ({{ checks.length }})</button>
    </nav>
    <div v-if="section === 'files'" class="review-files">
      <GcButton v-if="detail.files.nextCursor" :disabled="busy" class="review-files-more" @click="emit('more', 'files')">{{ copy.more }}</GcButton>
      <GcPrDiffViewer :files="detail.files.items" :selected-path="selectedPath" @selected-path="selectedPath = $event" />
    </div>
    <div v-else-if="section === 'comments'" class="review-comments">
      <article v-for="comment in detail.comments.items" :key="`${comment.threadId}:${comment.id}`">
        <header><strong>{{ comment.author }}</strong><span>{{ comment.createdAt }}</span><span v-if="comment.resolved">{{ copy.resolved }}</span>
          <span v-if="comment.headOid && comment.headOid !== detail.request.headOid">{{ copy.outdated }}</span></header>
        <code v-if="comment.path">{{ comment.path }}<template v-if="comment.line !== null">:{{ comment.line }}</template></code>
        <p>{{ comment.body }}</p>
      </article>
      <GcButton v-if="detail.comments.nextCursor" :disabled="busy" @click="emit('more', 'comments')">{{ copy.more }}</GcButton>
      <p v-if="!detail.comments.items.length && !detail.diagnostics.length" class="review-empty">{{ copy.noComments }}</p>
    </div>
    <div v-else class="review-checks">
      <article v-for="(check, index) in checks" :key="`${check.id}:${index}`">
        <strong>{{ check.name }}</strong><span>{{ check.conclusion ?? check.status }}</span>
        <span v-if="check.headOid !== detail.request.headOid">{{ copy.outdated }}</span>
        <a v-if="check.webUrl" :href="check.webUrl" target="_blank" rel="noopener noreferrer">{{ copy.openProvider }}</a>
      </article>
      <GcButton v-if="detail.checks.nextCursor" :disabled="busy" @click="emit('more', 'checks')">{{ copy.more }} · {{ copy.checks }}</GcButton>
      <GcButton v-if="detail.statuses.nextCursor" :disabled="busy" @click="emit('more', 'statuses')">{{ copy.more }}</GcButton>
      <p v-if="!checks.length && !detail.diagnostics.length" class="review-empty">{{ copy.noChecks }}</p>
    </div>
    <form ref="reviewForm" class="review-submit" @submit.prevent="emit('submit')">
      <h3>{{ copy.review }}</h3>
      <label>{{ copy.reviewBody }}<textarea :value="draft" rows="4" maxlength="65536" :disabled="submitting" @input="updateDraft" /></label>
      <p v-if="approvalWithoutComment" class="review-meta">{{ copy.gitlabApproval }}</p>
      <div class="review-submit-actions">
        <select :value="action" :disabled="submitting" :aria-label="copy.review" @change="updateAction"><option v-for="choice in detail.actions" :key="choice" :value="choice">{{ actionLabels[choice] }}</option></select>
        <GcButton variant="primary" :disabled="!canSubmit" @click="emit('submit')">{{ submitting ? copy.submitting : copy.submit }}</GcButton>
      </div>
      <p v-if="receipt" role="status" :class="{ 'review-uncertain': !receipt.confirmed }">{{ receipt.confirmed ? copy.confirmed : copy.uncertain }} {{ receipt.detail }}</p>
    </form>
  </section>
</template>

<style scoped>
.provider-review { min-width: 0; }
.review-header { padding: 20px 24px; }
.review-toolbar { display: flex; align-items: center; gap: 10px; margin-bottom: 18px; }
a { color: var(--gc-ac); font-size: 12px; }
.review-toolbar a { margin-left: auto; }
h2 { font-size: 19px; line-height: 1.5; font-weight: 650; }
.review-number, .review-meta, .review-head { color: var(--gc-tx3); }
.review-meta, .review-head { font-size: 12px; margin-top: 7px; overflow-wrap: anywhere; }
.review-description { margin-top: 16px; font-size: 13px; white-space: pre-wrap; overflow-wrap: anywhere; }
.review-diagnostics { padding: 12px 24px; background: var(--gc-panel); font-size: 12px; }
.review-diagnostics ul { margin-top: 6px; display: grid; gap: 4px; }
.review-tabs { display: flex; gap: 20px; padding: 0 24px; border-block: 1px solid var(--gc-bd); }
.review-tabs button { padding: 12px 0; color: var(--gc-tx3); font-size: 12px; border-bottom: 2px solid transparent; }
.review-tabs button.active { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.review-files { gap: var(--gc-island-gap); padding: var(--gc-island-gap); display: flex; flex-direction: column; min-height: 280px; max-height: 600px; }
.review-files-more { align-self: flex-start; }
.review-empty { padding: 28px; color: var(--gc-tx3); font-size: 13px; }
.review-comments, .review-checks { display: grid; gap: 12px; padding: 20px 24px; }
.review-comments article { padding: 14px; border: 1px solid var(--gc-bd); border-radius: 8px; }
.review-comments header, .review-checks article { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; font-size: 12px; }
.review-comments header span, .review-comments code { color: var(--gc-tx3); font-size: 11px; }
.review-comments p { margin-top: 10px; white-space: pre-wrap; overflow-wrap: anywhere; font-size: 13px; }
.review-checks article { padding-block: 10px; border-bottom: 1px solid var(--gc-bd); }
.review-checks a { margin-left: auto; }
.review-submit { padding: 20px 24px; border-top: 1px solid var(--gc-bd); display: grid; gap: 12px; }
h3 { font-size: 14px; font-weight: 650; }
label { display: grid; gap: 7px; font-size: 12px; }
textarea, select { background: var(--gc-panel); border: 1px solid var(--gc-bd); border-radius: 7px; padding: 10px; color: var(--gc-tx); }
textarea:focus, select:focus { outline: 2px solid var(--gc-ac); outline-offset: 1px; }
.review-submit-actions { display: flex; gap: 10px; justify-content: flex-end; }
.review-submit > p { font-size: 12px; }
.review-uncertain { color: var(--gc-ac); }
@media (max-width: 700px) { .review-files { max-height: none; } }
</style>
