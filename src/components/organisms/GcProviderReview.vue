<script setup lang="ts">
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import { computed, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import GcPrDiffViewer from '@/components/organisms/GcPrDiffViewer.vue'
import GcPrFinishReviewModal from '@/components/organisms/GcPrFinishReviewModal.vue'
import { groupProviderComments, toReviewThreadComment } from '@/composables/useReviewThreadComments'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import type { PendingCommentSummary, SelectableVerdict } from '@/constants/reviewDrafts'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import type { ProviderKind, ProviderReviewAction, ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewSection, ReviewAnchor } from '@/types/generated/bindings'

const props = defineProps<{ id: string; detail: ProviderReviewDetail; draft: string; action: ProviderReviewAction; kind: ProviderKind;
  busy: boolean; submitting: boolean; receipt: ProviderReviewReceipt | null;
  draftNotice?: string;
  section?: 'files' | 'comments' | 'checks'; selectedPath?: string | null; selectedAnchor?: ReviewAnchor | null; localAnalysisMode?: boolean }>()
const emit = defineEmits<{ draft: [body: string]; action: [action: ProviderReviewAction]; more: [section: ProviderReviewSection]; submit: []; refresh: []; back: []; section: [value: 'files' | 'comments' | 'checks']; selectedPath: [value: string | null] }>()

const drafts = useReviewDraftsStore()
const commentGroups = computed(() => groupProviderComments(props.detail.comments.items))
const finishReviewOpen = ref(false)
// see NGG-232 C3/round3: keep the legacy submit form visible until
// drafts.isDurable resolves (NGG-341/NGG-232).
const hasDraftRecord = computed(() => drafts.isDurable(props.id))
const pendingComments = computed<readonly PendingCommentSummary[]>(() => (
  drafts.records[props.id]?.draft?.comments.map((comment) => ({
    id: comment.id,
    path: comment.path,
    line: comment.lineStart,
    body: comment.body,
  })) ?? []
))
// see NGG-232 m8: a review with no baseOid can never anchor a draft; don't
// open a modal that promises a flow ensureDraft was just refused for.
function openFinishReview(): void {
  if (props.detail.request.baseOid === null) return
  drafts.ensureDraft(props.id, props.detail.request.baseOid, props.detail.request.headOid)
  finishReviewOpen.value = true
}
function closeFinishReview(): void { finishReviewOpen.value = false }
async function submitFinishReview(verdict: SelectableVerdict, summary: string): Promise<void> {
  const confirmed = await drafts.submitDraft(props.id, verdict, summary)
  if (confirmed) finishReviewOpen.value = false
}
// see NGG-232 M2: the backend-authoritative exit path out of Unconfirmed —
// confirmReviewDraftSubmission / reopenUnconfirmedReviewDraft had no caller.
const isUnconfirmed = computed(() => drafts.records[props.id]?.draft?.state === 'unconfirmed')
const unconfirmedBusy = ref(false)
async function confirmDraftSubmitted(): Promise<void> {
  unconfirmedBusy.value = true
  try { await drafts.confirmSubmission(props.id) } finally { unconfirmedBusy.value = false }
}
async function reopenDraftSubmission(): Promise<void> {
  unconfirmedBusy.value = true
  try { await drafts.reopenDraft(props.id) } finally { unconfirmedBusy.value = false }
}
const confirmingDiscardReview = ref(false)
function requestDiscardReview(): void { confirmingDiscardReview.value = true }
function cancelDiscardReview(): void { confirmingDiscardReview.value = false }
async function confirmDiscardReview(): Promise<void> {
  confirmingDiscardReview.value = false
  await drafts.discardDraft(props.id)
}
const localSection = ref<'files' | 'comments' | 'checks'>('files')
const localPath = ref<string | null>(null)
const section = computed({ get: () => props.section ?? localSection.value, set: (value: 'files' | 'comments' | 'checks') => { localSection.value = value; emit('section', value) } })
const selectedPath = computed({ get: () => props.selectedPath === undefined ? localPath.value : props.selectedPath, set: (value: string | null) => { localPath.value = value; emit('selectedPath', value) } })
const reviewForm = ref<HTMLFormElement | null>(null)
function showSection(value: 'files' | 'comments' | 'checks'): void { section.value = value }
function focusReview(): void {
  if (reviewForm.value) {
    reviewForm.value.scrollIntoView({ block: 'nearest' })
    reviewForm.value.querySelector('textarea')?.focus()
    return
  }
  openFinishReview()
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
        <GcButton v-if="hasDraftRecord" variant="primary" :disabled="busy || isUnconfirmed" @click="openFinishReview">{{ draftCopy.finishReview }}<template v-if="drafts.pendingCount(id) > 0"> ({{ drafts.pendingCount(id) }})</template></GcButton>
        <GcButton v-else variant="primary" :disabled="busy || submitting" @click="focusReview">{{ copy.review }}</GcButton>
        <GcButton v-if="hasDraftRecord && drafts.records[id]?.draft" :disabled="busy || isUnconfirmed" @click="requestDiscardReview">{{ draftCopy.discardReview }}</GcButton>
        <a :href="detail.request.webUrl" target="_blank" rel="noopener noreferrer">{{ copy.openProvider }}</a>
      </div>
      <div v-if="isUnconfirmed" class="discard-review-confirm" role="alert" :aria-label="draftCopy.unconfirmedTitle">
        <p><strong>{{ draftCopy.unconfirmedTitle }}</strong> {{ draftCopy.unconfirmedBody }}</p>
        <div class="discard-review-confirm-actions">
          <GcButton :disabled="unconfirmedBusy" @click="reopenDraftSubmission">{{ draftCopy.reopenSubmission }}</GcButton>
          <GcButton variant="primary" :disabled="unconfirmedBusy" @click="confirmDraftSubmitted">{{ draftCopy.confirmSubmitted }}</GcButton>
        </div>
      </div>
      <div v-if="confirmingDiscardReview" class="discard-review-confirm" role="alertdialog" :aria-label="draftCopy.discardReviewTitle">
        <p>{{ draftCopy.discardReviewBody }}</p>
        <div class="discard-review-confirm-actions">
          <GcButton @click="cancelDiscardReview">{{ draftCopy.keepEditing }}</GcButton>
          <GcButton variant="primary" @click="confirmDiscardReview">{{ draftCopy.discardReviewConfirm }}</GcButton>
        </div>
      </div>
      <slot name="stack-navigation" />
      <h2><span class="review-number">#{{ detail.request.number }}</span> {{ detail.request.title }}</h2>
      <p class="review-meta">{{ detail.request.author }} · {{ detail.request.sourceBranch }} → {{ detail.request.targetBranch }}
        <span v-if="detail.request.draft"> · {{ copy.draft }}</span><span v-if="detail.request.fromFork"> · {{ copy.fork }}</span>
      </p>
      <div class="review-supporting-meta">
        <span>{{ copy.head }} <code>{{ detail.request.headOid }}</code></span>
        <span v-if="draftNotice" role="note">{{ draftNotice }}</span>
      </div>
      <details v-if="detail.request.body" class="review-description">
        <summary>{{ copy.description }}</summary>
        <div class="review-description-body"><GcIssueText :text="detail.request.body" /></div>
      </details>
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
      <GcPrDiffViewer :files="detail.files.items" :selected-path="selectedPath" :review-tab-id="id"
        :base-oid="detail.request.baseOid" :head-oid="detail.request.headOid" :comments="detail.comments.items"
        :pr-author="detail.request.author" :selected-anchor="selectedAnchor" :local-analysis-mode="localAnalysisMode" @selected-path="selectedPath = $event" />
    </div>
    <div v-else-if="section === 'comments'" class="review-comments">
      <GcPrCommentThread v-for="group in commentGroups" :key="group.key" :comments="group.comments.map(toReviewThreadComment)"
        :pr-author="detail.request.author" :resolved="group.comments.some(comment => comment.resolved === true)"
        resolve-disabled :resolve-disabled-reason="draftCopy.resolveUnsupported"
        reply-disabled :reply-disabled-reason="draftCopy.replyRequiresDiff" />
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
    <form v-if="!hasDraftRecord" ref="reviewForm" class="review-submit" @submit.prevent="emit('submit')">
      <h3>{{ copy.review }}</h3>
      <label>{{ copy.reviewBody }}<textarea :value="draft" rows="4" maxlength="65536" :disabled="submitting" @input="updateDraft" /></label>
      <p v-if="approvalWithoutComment" class="review-meta">{{ copy.gitlabApproval }}</p>
      <div class="review-submit-actions">
        <select :value="action" :disabled="submitting" :aria-label="copy.review" @change="updateAction"><option v-for="choice in detail.actions" :key="choice" :value="choice">{{ actionLabels[choice] }}</option></select>
        <GcButton variant="primary" :disabled="!canSubmit" @click="emit('submit')">{{ submitting ? copy.submitting : copy.submit }}</GcButton>
      </div>
      <p v-if="receipt" role="status" :class="{ 'review-uncertain': !receipt.confirmed }">{{ receipt.confirmed ? copy.confirmed : copy.uncertain }} {{ receipt.detail }}</p>
    </form>
    <GcPrFinishReviewModal :open="finishReviewOpen" :comments="pendingComments"
      :submitting="drafts.records[id]?.submitting ?? false" :submit-error="drafts.records[id]?.submitError ?? null"
      @close="closeFinishReview" @submit="submitFinishReview" />
  </section>
</template>

<style scoped>
.provider-review { display: flex; min-width: 0; min-height: 0; flex: 1; flex-direction: column; overflow: hidden; }
.review-header { flex: none; padding: var(--gc-size-10) var(--gc-size-14); }
.review-toolbar { display: flex; align-items: center; gap: var(--gc-size-8); margin-bottom: var(--gc-size-8); }
.discard-review-confirm { display: grid; gap: 8px; margin-top: 10px; padding: 12px; border: 1px solid var(--gc-bd); border-radius: 8px; font-size: 12px; }
.discard-review-confirm-actions { display: flex; justify-content: flex-end; gap: 8px; }
a { color: var(--gc-ac); font-size: 12px; }
.review-toolbar a { margin-left: auto; }
h2 { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-16); line-height: 1.35; font-weight: 650; }
.review-number, .review-meta, .review-supporting-meta { color: var(--gc-tx3); }
.review-meta { margin-top: var(--gc-size-4); font-size: var(--gc-size-11_5); overflow-wrap: anywhere; }
.review-supporting-meta { display: flex; flex-wrap: wrap; gap: var(--gc-size-6) var(--gc-size-16); margin-top: var(--gc-size-4); font-size: var(--gc-size-10_5); }
.review-supporting-meta code { font-family: var(--gc-font-mono); }
.review-description { margin-top: var(--gc-size-8); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.review-description summary { cursor: pointer; color: var(--gc-tx3); }
.review-description-body { max-height: var(--gc-size-150); margin-top: var(--gc-size-8); overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; }
.review-diagnostics { padding: 12px 24px; background: var(--gc-panel); font-size: 12px; }
.review-diagnostics ul { margin-top: 6px; display: grid; gap: 4px; }
.review-tabs { display: flex; flex: none; gap: var(--gc-size-18); padding: 0 var(--gc-size-14); border-block: var(--gc-size-1) solid var(--gc-bd); }
.review-tabs button { padding: var(--gc-size-8) 0; color: var(--gc-tx3); font-size: var(--gc-size-12); border-bottom: var(--gc-size-2) solid transparent; }
.review-tabs button.active { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.review-files { gap: var(--gc-size-8); padding: var(--gc-size-8); display: flex; flex: 1; flex-direction: column; min-height: 0; overflow: hidden; }
.review-files-more { align-self: flex-start; }
.review-empty { padding: 28px; color: var(--gc-tx3); font-size: 13px; }
.review-comments, .review-checks { display: grid; min-height: 0; flex: 1; align-content: start; gap: 12px; overflow: auto; padding: 20px 24px; }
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
@media (max-width: 700px) {
  .review-toolbar { flex-wrap: wrap; }
  .review-toolbar a { margin-left: 0; }
  .review-header { padding-inline: var(--gc-size-10); }
}
</style>
