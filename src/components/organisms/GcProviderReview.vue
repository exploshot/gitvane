<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import GcPrDiffViewer from '@/components/organisms/GcPrDiffViewer.vue'
import GcCiInsights from '@/components/organisms/GcCiInsights.vue'
import GcPrFinishReviewModal from '@/components/organisms/GcPrFinishReviewModal.vue'
import { groupProviderComments, toReviewThreadComment } from '@/composables/useReviewThreadComments'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { bridgeReviewBusComment } from '@/api/agentBus'
import { AGENT_BUS_COPY } from '@/constants/agentBus'
import { useAgentBusStore } from '@/stores/agentBus'
import { useMessagesStore } from '@/stores/messages'
import { useShellStore } from '@/stores/shell'
import { PROVIDER_COPY as copy, PROVIDER_TERMINAL_CHECK_STATUSES } from '@/constants/providers'
import { REVIEW_DIFF_COPY, reviewFilesCountLabel } from '@/constants/reviewDiff'
import type { ReviewStackScope } from '@/constants/reviewFileTree'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import type { PendingCommentSummary, SelectableVerdict } from '@/constants/reviewDrafts'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import type { ReviewTabSection } from '@/stores/reviewTabs'
import type { BusReviewBridge, ProviderCheck, ProviderKind, ProviderReviewAction, ProviderReviewComment, ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewSection, ReviewAnchor, ReviewPriority } from '@/types/generated/bindings'

const props = defineProps<{ id: string; detail: ProviderReviewDetail; draft: string; action: ProviderReviewAction; kind: ProviderKind | null;
  busy: boolean; submitting: boolean; receipt: ProviderReviewReceipt | null;
  section?: ReviewTabSection; selectedPath?: string | null; selectedAnchor?: ReviewAnchor | null; localAnalysisMode?: boolean;
  filesTruncated?: number; filesAutoPaging?: boolean; filesPageError?: string | null; priorityByPath?: Readonly<Record<string, ReviewPriority>>;
  stackScope?: ReviewStackScope | null; linkedRepositoryPath?: string | null; linkedMergeBaseOid?: string | null }>()
const emit = defineEmits<{ draft: [body: string]; action: [action: ProviderReviewAction]; more: [section: ProviderReviewSection]; submit: []; section: [value: ReviewTabSection]; selectedPath: [value: string | null]; clearStackScope: [] }>()
const filesCountLabel = computed(() => reviewFilesCountLabel(props.detail.request.changedFiles,
  props.detail.files.items.length, props.detail.files.nextCursor !== null || props.filesAutoPaging === true))

const drafts = useReviewDraftsStore()
const reviews = useReviewTabsStore()
const jobLog = computed(() => reviews.jobLogs[props.id] ?? null)
useBackgroundStatusTask({ kind: 'component-progress', active: () => jobLog.value?.loading === true,
  repoPath: () => props.linkedRepositoryPath ?? null, subject: () => copy.jobLogLoading,
  identityKey: () => props.id, failure: () => jobLog.value?.error ?? null })
const commentGroups = computed(() => groupProviderComments(props.detail.comments.items))
const agentBus = useAgentBusStore()
const messages = useMessagesStore()
watch(() => props.receipt, value => {
  if (value?.confirmed) messages.add({ key: `review-receipt:${props.id}:${value.detail}`, severity: 'info', source: copy.title,
    text: `${copy.confirmed} ${value.detail}` })
})
const shell = useShellStore()
async function openAgentThread(group: { key: string; comments: readonly ProviderReviewComment[] }): Promise<void> {
  const reviewRef = `${props.detail.request.webUrl}#thread=${group.key}`
  try {
    let bridge: BusReviewBridge | null = null
    for (const comment of group.comments) {
      bridge = await bridgeReviewBusComment(reviewRef, comment.id, comment.body)
    }
    if (bridge !== null) agentBus.focusBridge(bridge)
    shell.navigate({ view: 'agents', surface: shell.repositorySurface })
  } catch (reason) {
    messages.add({ key: `review:bridge:${props.id}`, severity: 'error', source: copy.title,
      text: reason instanceof Error ? reason.message : AGENT_BUS_COPY.reviewBridgeFailed })
  }
}
const finishReviewOpen = ref(false)
const finishReviewUnavailable = ref<string | null>(null)
// see NGG-232 C3/round3: keep the legacy submit form visible until
// drafts.isDurable resolves (NGG-341/NGG-232).
const hasDraftRecord = computed(() => drafts.isDurable(props.id) || drafts.pendingCount(props.id) > 0)
const pendingComments = computed<readonly PendingCommentSummary[]>(() => (
  [
    ...(drafts.records[props.id]?.draft?.comments ?? []),
    ...(drafts.records[props.id]?.sessionDraft?.comments ?? []),
  ].map((comment) => ({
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
  const draft = drafts.ensureDraft(props.id, props.detail.request.baseOid, props.detail.request.headOid)
  if (draft === null) {
    const record = drafts.records[props.id]
    finishReviewUnavailable.value = record === undefined || record.localRepositoryId === null
      ? draftCopy.unavailable
      : draftCopy.pullRequestUnavailable
    return
  }
  finishReviewUnavailable.value = null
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
const isSubmittingDraft = computed(() => drafts.records[props.id]?.draft?.state === 'submitting')
const isDraftUnavailable = computed(() => ['unavailable', 'authorization'].includes(drafts.records[props.id]?.syncState ?? ''))
const isInterrupted = computed(() => isSubmittingDraft.value && !isDraftUnavailable.value && !drafts.records[props.id]?.submitting && !props.submitting)
const unconfirmedBusy = ref(false)
async function confirmDraftSubmitted(): Promise<void> {
  unconfirmedBusy.value = true
  try { await drafts.confirmSubmission(props.id) } finally { unconfirmedBusy.value = false }
}
async function reconcileDraftSubmission(): Promise<void> {
  unconfirmedBusy.value = true
  try { await drafts.reconcileSubmission(props.id) } finally { unconfirmedBusy.value = false }
}
async function reopenDraftSubmission(): Promise<void> {
  unconfirmedBusy.value = true
  try { await drafts.reopenDraft(props.id) } finally { unconfirmedBusy.value = false }
}
const confirmingDiscardReview = ref(false)
watch(isDraftUnavailable, unavailable => {
  if (unavailable) confirmingDiscardReview.value = false
}, { flush: 'sync' })
function requestDiscardReview(): void {
  if (!isDraftUnavailable.value) confirmingDiscardReview.value = true
}
function cancelDiscardReview(): void { confirmingDiscardReview.value = false }
async function confirmDiscardReview(): Promise<void> {
  confirmingDiscardReview.value = false
  if (isDraftUnavailable.value) return
  await drafts.discardDraft(props.id)
}
const localSection = ref<ReviewTabSection>('files')
const localPath = ref<string | null>(null)
const section = computed({ get: () => props.section ?? localSection.value, set: (value: ReviewTabSection) => { localSection.value = value; emit('section', value) } })
const selectedPath = computed({ get: () => props.selectedPath === undefined ? localPath.value : props.selectedPath, set: (value: string | null) => { localPath.value = value; emit('selectedPath', value) } })
const reviewForm = ref<HTMLFormElement | null>(null)
const reviewTrigger = ref<InstanceType<typeof GcButton> | null>(null)
const diffViewer = ref<InstanceType<typeof GcPrDiffViewer> | null>(null)
const reviewComposerOpen = ref(false)
function showSection(value: ReviewTabSection): void { section.value = value }
function focusReview(): void {
  if (hasDraftRecord.value) {
    openFinishReview()
    return
  }
  reviewComposerOpen.value = true
  void nextTick(() => {
    reviewForm.value?.scrollIntoView?.({ block: 'nearest' })
    reviewForm.value?.querySelector('textarea')?.focus()
  })
}
function closeReviewComposer(): void {
  reviewComposerOpen.value = false
  void nextTick(() => reviewTrigger.value?.focus())
}
function stepFile(delta: number): void { diffViewer.value?.stepFile(delta) }
defineExpose({ showSection, focusReview, stepFile })
const checks = computed(() => [...props.detail.checks.items, ...props.detail.statuses.items])
const ciRepository = computed(() => {
  const context = reviews.records[props.id]?.context
  return context === undefined ? null : {
    connectionId: context.connectionId, remoteId: context.remoteId,
    fullPath: context.fullPath, webUrl: '', canWrite: false,
  }
})
function canOpenJobLog(check: ProviderCheck, index: number): boolean {
  return index < props.detail.checks.items.length && (check.conclusion !== null
    || (PROVIDER_TERMINAL_CHECK_STATUSES as readonly string[]).includes(check.status))
}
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
    <header class="review-actions-bar">
      <div class="review-toolbar">
        <GcButton v-if="hasDraftRecord" variant="primary" :disabled="busy || isDraftUnavailable || isUnconfirmed || isSubmittingDraft" @click="openFinishReview">{{ draftCopy.finishReview }}<template v-if="drafts.pendingCount(id) > 0"> ({{ drafts.pendingCount(id) }})</template></GcButton>
        <GcButton v-else ref="reviewTrigger" variant="primary" :disabled="busy || submitting" @click="focusReview">{{ copy.review }}</GcButton>
        <GcButton v-if="hasDraftRecord && drafts.records[id]?.draft" :disabled="busy || isDraftUnavailable || isUnconfirmed || isSubmittingDraft" @click="requestDiscardReview">{{ draftCopy.discardReview }}</GcButton>
        <GcMenuButton :label="REVIEW_DIFF_COPY.stackActions" :disabled="busy || submitting"
          trigger-class="rounded-gc-4 border border-bd p-gc-6 text-tx3 hover:bg-elev hover:text-tx">
          <GcIcon name="moreHorizontal" />
          <template #panel><slot name="stack-navigation" /></template>
        </GcMenuButton>
      </div>
      <p v-if="finishReviewUnavailable" role="alert">{{ finishReviewUnavailable }}</p>
      <p v-if="isDraftUnavailable" role="alert" :data-ui="drafts.records[id]?.syncState === 'authorization' ? 'review-draft.authorization' : 'review-draft.unavailable'">{{ drafts.records[id]?.error ?? draftCopy.unavailable }}</p>
      <div v-if="isInterrupted" class="discard-review-confirm" role="alert" :aria-label="draftCopy.interruptedTitle">
        <p><strong>{{ draftCopy.interruptedTitle }}</strong> {{ draftCopy.interruptedBody }}</p>
        <p v-if="drafts.records[id]?.error">{{ drafts.records[id]?.error }}</p>
        <p v-if="drafts.records[id]?.submitError">{{ drafts.records[id]?.submitError }}</p>
        <div class="discard-review-confirm-actions">
          <GcButton data-ui="review-draft.discard-interrupted" :disabled="unconfirmedBusy || drafts.records[id]?.submitting || submitting" @click="requestDiscardReview">{{ draftCopy.discardReview }}</GcButton>
          <GcButton data-ui="review-draft.check-interrupted" :disabled="unconfirmedBusy || drafts.records[id]?.submitting || submitting" @click="reconcileDraftSubmission">{{ draftCopy.reconcileSubmission }}</GcButton>
        </div>
      </div>
      <div v-if="isUnconfirmed && !isDraftUnavailable" class="discard-review-confirm" role="alert" :aria-label="draftCopy.unconfirmedTitle">
        <p><strong>{{ draftCopy.unconfirmedTitle }}</strong> {{ draftCopy.unconfirmedBody }}</p>
        <p v-if="drafts.records[id]?.error">{{ drafts.records[id]?.error }}</p>
        <p v-if="drafts.records[id]?.submitError">{{ drafts.records[id]?.submitError }}</p>
        <div class="discard-review-confirm-actions">
          <GcButton :disabled="unconfirmedBusy" @click="requestDiscardReview">{{ draftCopy.discardReview }}</GcButton>
          <GcButton :disabled="unconfirmedBusy" @click="reconcileDraftSubmission">{{ draftCopy.reconcileSubmission }}</GcButton>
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
    </header>
    <nav class="review-tabs" :aria-label="copy.review">
      <button type="button" :class="{ active: section === 'files' }" @click="section = 'files'">{{ copy.files }} ({{ filesCountLabel }})</button>
      <button type="button" :class="{ active: section === 'comments' }" @click="section = 'comments'">{{ copy.comments }} ({{ detail.comments.items.length }})</button>
      <button type="button" :class="{ active: section === 'checks' }" @click="section = 'checks'">{{ copy.checks }} ({{ checks.length }})</button>
    </nav>
    <div v-if="section === 'constellation'" class="review-constellation-host"><slot name="constellation" /></div>
    <div v-else-if="section === 'files'" class="review-files">
      <GcPrDiffViewer ref="diffViewer" :files="detail.files.items" :selected-path="selectedPath" :review-tab-id="id"
        :base-oid="detail.request.baseOid" :head-oid="detail.request.headOid" :comments="detail.comments.items"
        :pr-author="detail.request.author" :selected-anchor="selectedAnchor" :local-analysis-mode="localAnalysisMode"
        :priority-by-path="priorityByPath" :stack-scope="stackScope"
        :linked-repository-path="linkedRepositoryPath"
        :linked-merge-base-oid="linkedMergeBaseOid"
        :expected-file-count="detail.request.changedFiles"
        :files-truncated="filesTruncated" :files-auto-paging="filesAutoPaging" :files-page-error="filesPageError"
        @selected-path="selectedPath = $event"
        @clear-stack-scope="emit('clearStackScope')" />
    </div>
    <div v-else-if="section === 'comments'" class="review-comments">
      <div v-for="group in commentGroups" :key="group.key">
      <GcPrCommentThread :comments="group.comments.map(toReviewThreadComment)"
        :pr-author="detail.request.author" :resolved="group.comments.some(comment => comment.resolved === true)"
        resolve-disabled :resolve-disabled-reason="draftCopy.resolveUnsupported"
        reply-disabled :reply-disabled-reason="draftCopy.replyRequiresDiff" />
      <GcButton size="row" :data-ui="`review-bus.open.${group.key}`" @click="openAgentThread(group)">{{ AGENT_BUS_COPY.openReviewThread }}</GcButton>
      </div>
      <GcButton v-if="detail.comments.nextCursor" :disabled="busy" @click="emit('more', 'comments')">{{ copy.more }}</GcButton>
      <p v-if="!detail.comments.items.length" class="review-empty">{{ copy.noComments }}</p>
    </div>
    <div v-else class="review-checks">
      <GcCiInsights :repository="ciRepository" :number="detail.request.number" :repo-path="linkedRepositoryPath ?? null" />
      <article v-for="(check, index) in checks" :key="`${check.id}:${index}`">
        <strong>{{ check.name }}</strong><span>{{ check.conclusion ?? check.status }}</span>
        <span v-if="check.headOid !== detail.request.headOid">{{ copy.outdated }}</span>
        <GcButton v-if="canOpenJobLog(check, index)"
          size="row" :disabled="jobLog?.loading === true" data-ui="provider-check.open-log" @click="reviews.openJobLog(id, check.id)">{{ copy.openJobLog }}</GcButton>
        <a v-if="check.webUrl" :href="check.webUrl" target="_blank" rel="noopener noreferrer">{{ copy.openProvider }}</a>
      </article>
      <section v-if="jobLog !== null" class="review-job-log" data-ui="provider-check.log">
        <GcButton size="row" @click="reviews.closeJobLog(id)">{{ copy.closeJobLog }}</GcButton>
        <GcMessageRelay v-if="jobLog.error" :message="jobLog.error" />
        <p v-if="jobLog.log?.truncated" role="status">{{ copy.jobLogTruncated }}</p>
        <pre v-if="jobLog.log" data-ui="provider-check.log-text">{{ jobLog.log.lines.map(line => line.text).join('\n') }}</pre>
      </section>
      <GcButton v-if="detail.checks.nextCursor" :disabled="busy" @click="emit('more', 'checks')">{{ copy.more }} · {{ copy.checks }}</GcButton>
      <GcButton v-if="detail.statuses.nextCursor" :disabled="busy" @click="emit('more', 'statuses')">{{ copy.more }}</GcButton>
      <p v-if="!checks.length" class="review-empty">{{ copy.noChecks }}</p>
    </div>
    <form v-if="!hasDraftRecord && reviewComposerOpen" ref="reviewForm" class="review-submit" @submit.prevent="emit('submit')">
      <h3>{{ copy.review }}</h3>
      <label>{{ copy.reviewBody }}<textarea :value="draft" rows="4" maxlength="65536" :disabled="submitting" @input="updateDraft" /></label>
      <p v-if="approvalWithoutComment" class="review-submit-note">{{ copy.gitlabApproval }}</p>
      <div class="review-submit-actions">
        <GcButton :disabled="submitting" @click="closeReviewComposer">{{ draftCopy.cancel }}</GcButton>
        <select :value="action" :disabled="submitting" :aria-label="copy.review" @change="updateAction"><option v-for="choice in detail.actions" :key="choice" :value="choice">{{ actionLabels[choice] }}</option></select>
        <GcButton variant="primary" :disabled="!canSubmit" @click="emit('submit')">{{ submitting ? copy.submitting : copy.submit }}</GcButton>
      </div>
      <p v-if="receipt && !receipt.confirmed" role="status" class="review-uncertain">{{ copy.uncertain }} {{ receipt.detail }}</p>
    </form>
    <GcPrFinishReviewModal :open="finishReviewOpen" :comments="pendingComments"
      :submitting="drafts.records[id]?.submitting ?? false" :submit-error="drafts.records[id]?.submitError ?? null"
      @close="closeFinishReview" @submit="submitFinishReview" />
  </section>
</template>

<style scoped>
.provider-review { display: flex; min-width: 0; min-height: 0; flex: 1; flex-direction: column; overflow: hidden; }
.review-actions-bar { flex: none; padding: var(--gc-size-6) var(--gc-size-12); }
.review-toolbar { display: flex; align-items: center; flex-wrap: wrap; justify-content: flex-end; gap: var(--gc-size-6); }
.review-constellation-host { display: flex; flex: 1; min-height: 0; min-width: 0; }
.review-toolbar :deep(.stack-review) { padding: 0; }
.discard-review-confirm { display: grid; gap: var(--gc-size-8); margin-top: var(--gc-size-10); padding: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); font-size: var(--gc-size-12); }
.discard-review-confirm-actions { display: flex; justify-content: flex-end; gap: var(--gc-size-8); }
.review-tabs { display: flex; flex: none; gap: var(--gc-size-14); padding: 0 var(--gc-size-12); border-block: var(--gc-size-1) solid var(--gc-bd); }
.review-tabs button { padding: var(--gc-size-8) 0; color: var(--gc-tx3); font-size: var(--gc-size-12); border-bottom: var(--gc-size-2) solid transparent; }
.review-tabs button.active { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.review-files { gap: var(--gc-size-6); padding: var(--gc-size-6); display: flex; flex: 1; flex-direction: column; min-height: 0; overflow: hidden; }
.review-empty { padding: var(--gc-size-28); color: var(--gc-tx3); font-size: var(--gc-size-13); }
.review-comments, .review-checks { display: grid; min-height: 0; flex: 1; align-content: start; gap: var(--gc-size-12); overflow: auto; padding: var(--gc-size-20) var(--gc-size-24); }
.review-comments article { padding: var(--gc-size-14); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); }
.review-comments header, .review-checks article { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-12); font-size: var(--gc-size-12); }
.review-comments header span, .review-comments code { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.review-comments p { margin-top: var(--gc-size-10); white-space: pre-wrap; overflow-wrap: anywhere; font-size: var(--gc-size-13); }
.review-checks article { padding-block: var(--gc-size-10); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.review-job-log { min-width: 0; max-height: 24rem; overflow: auto; }
.review-job-log pre { white-space: pre-wrap; overflow-wrap: anywhere; }
.review-checks a { margin-left: auto; }
.review-submit { padding: var(--gc-size-20) var(--gc-size-24); border-top: var(--gc-size-1) solid var(--gc-bd); display: grid; gap: var(--gc-size-12); }
h3 { font-size: var(--gc-size-14); font-weight: 650; }
label { display: grid; gap: var(--gc-size-7); font-size: var(--gc-size-12); }
textarea, select { background: var(--gc-panel); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); padding: var(--gc-size-10); color: var(--gc-tx); }
textarea:focus, select:focus { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-submit-note { color: var(--gc-tx3); font-size: var(--gc-size-11_5); }
.review-submit-actions { display: flex; gap: var(--gc-size-10); justify-content: flex-end; }
.review-submit > p { font-size: var(--gc-size-12); }
.review-uncertain { color: var(--gc-ac); }
@media (max-width: 700px) {
  .review-toolbar { justify-content: flex-start; }
  .review-actions-bar { padding-inline: var(--gc-size-10); }
}
</style>
