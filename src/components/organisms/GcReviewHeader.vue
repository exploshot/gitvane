<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import { computed, inject } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { reportOidCopyFailure } from '@/composables/reportOidCopyFailure'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcReviewHeaderActions from '@/components/molecules/GcReviewHeaderActions.vue'
import { REVIEW_ISSUE_REPOSITORY_CONTEXT } from '@/composables/reviewIssueRepository'
import { ISSUE_TRACKER_COPY as issueCopy } from '@/constants/issueTracker'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { REVIEW_ANALYSIS_COPY, REVIEW_RECOVERY_COPY } from '@/constants/reviewAnalysis'
import { REVIEW_TITLE_ISSUE_SUFFIX_PATTERN } from '@/constants/issueTracker'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import { REVIEW_DRAFT_COPY, REVIEW_DRAFT_SAVED_TIME_FORMAT } from '@/constants/reviewDrafts'
import { UI_LOCALE } from '@/constants/locale'
import type { LocalPullRequestRecord, ProviderReviewDetail, WorkspaceReview } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  detail?: ProviderReviewDetail | null
  localRecord?: LocalPullRequestRecord | null
  context?: WorkspaceReview | null
  fallbackTitle?: string | null
  busy?: boolean
  submitting?: boolean
  canAnalyze?: boolean
  analyzing?: boolean
  draftNotice?: string | null
  draftSavedAt?: number | null
  draftWarning?: boolean
  draftCanLink?: boolean
  recovering?: boolean
  canRecover?: boolean
  hasDraft?: boolean
  draftCount?: number
  canDiscard?: boolean
  draftActionDisabled?: boolean
}>(), {
  detail: null,
  localRecord: null,
  context: null,
  fallbackTitle: null,
  busy: false,
  submitting: false,
  canAnalyze: false,
  analyzing: false,
  draftNotice: null,
  draftSavedAt: null,
  draftWarning: false,
  draftCanLink: false,
  recovering: false,
  canRecover: false,
  hasDraft: false,
  draftCount: 0,
  canDiscard: false,
  draftActionDisabled: false,
})
const emit = defineEmits<{ refresh: []; analyze: []; recover: []; preview: []; review: []; discard: []; linkRepository: [] }>()

const issueRepository = inject(REVIEW_ISSUE_REPOSITORY_CONTEXT, null)
const identity = computed(() => props.localRecord?.id ?? `#${props.detail?.request.number ?? props.context?.number ?? ''}`)
const title = computed(() => {
  const current = props.localRecord?.title ?? props.detail?.request.title
  if (current !== undefined) return current
  const fallback = props.fallbackTitle ?? ''
  const prefix = `${identity.value} `
  return fallback.startsWith(prefix) ? fallback.slice(prefix.length) : fallback === identity.value ? '' : fallback
})
const titleMatch = computed(() => title.value.match(REVIEW_TITLE_ISSUE_SUFFIX_PATTERN))
const titleIssue = computed(() => titleMatch.value?.[1] ?? null)
const titleText = computed(() => {
  const match = titleMatch.value
  return match === null ? title.value : title.value.slice(0, -match[0].length)
})
const savedLabel = computed(() => props.draftNotice === REVIEW_DRAFT_COPY.persisted && props.draftSavedAt !== null
  ? REVIEW_DRAFT_COPY.savedAt(new Intl.DateTimeFormat(UI_LOCALE, REVIEW_DRAFT_SAVED_TIME_FORMAT).format(new Date(props.draftSavedAt * MILLISECONDS_PER_SECOND)))
  : props.draftNotice === REVIEW_DRAFT_COPY.persisted ? REVIEW_DRAFT_COPY.saved : REVIEW_DRAFT_COPY.sessionOnly)
const selectedIssueRepository = computed({
  get: () => issueRepository?.reviewRepository.value ?? '',
  set: (repoPath: string) => { if (issueRepository !== null) issueRepository.reviewRepository.value = repoPath === '' ? null : repoPath },
})
</script>

<template>
  <header class="review-header">
    <div class="review-identity">
      <h2 class="review-title">
        <span class="review-number">{{ identity }}</span>
        <span class="review-title-text"><GcIssueText :text="titleText" /> <GcIssueText v-if="titleIssue" :text="titleIssue" /></span>
      </h2>
      <GcReviewHeaderActions :provider="detail !== null" :busy="busy" :submitting="submitting"
        :has-draft="hasDraft" :draft-count="draftCount" :can-discard="canDiscard"
        :draft-action-disabled="draftActionDisabled" @preview="emit('preview')" @review="emit('review')" @discard="emit('discard')">
        <template #menu>
          <GcMenuItem :disabled="busy || submitting" @click="emit('refresh')">{{ copy.refresh }}</GcMenuItem>
          <GcMenuItem v-if="detail && canAnalyze" :disabled="busy || analyzing" @click="emit('analyze')">{{ REVIEW_ANALYSIS_COPY.analyze }}</GcMenuItem>
          <GcMenuItem v-if="canRecover" :disabled="recovering" data-review-recover @click="emit('recover')">
            {{ recovering ? REVIEW_RECOVERY_COPY.syncing : REVIEW_RECOVERY_COPY.syncAndRetry }}
          </GcMenuItem>
          <GcMenuItem v-if="detail" :href="detail.request.webUrl">{{ copy.openProvider }}</GcMenuItem>
          <slot name="actions" />
        </template>
      </GcReviewHeaderActions>
    </div>
    <p v-if="detail" class="review-meta">
      <span v-if="context">{{ context.fullPath }} · </span>{{ detail.request.author }} · <GcBranchChip :name="detail.request.sourceBranch" /> → <GcBranchChip :name="detail.request.targetBranch" />
      <span v-if="detail.request.draft"> · {{ copy.draft }}</span><span v-if="detail.request.fromFork"> · {{ copy.fork }}</span>
    </p>
    <p v-else-if="localRecord" class="review-meta">
      <GcOidToken :oid="localRecord.base_oid" mode="short" /> → <GcOidToken :oid="localRecord.head_oid" mode="short" /> · <GcStatusPill tone="neutral" :label="LOCAL_PULL_REQUEST_COPY.state[localRecord.state]" />
    </p>
    <p v-else-if="context" class="review-meta">{{ context.fullPath }}</p>
    <div class="review-supporting-meta">
      <span v-if="detail" class="review-head-oid">{{ copy.head }} <GcOidToken @copy-error="reportOidCopyFailure" :oid="detail.request.headOid" /></span>
      <span v-else-if="localRecord">{{ LOCAL_PULL_REQUEST_COPY.baseLabel }} <GcOidToken :oid="localRecord.base_oid" mode="short" /></span>
      <span v-if="localRecord">{{ LOCAL_PULL_REQUEST_COPY.headLabel }} <GcOidToken :oid="localRecord.head_oid" mode="short" /></span>
      <GcStatusPill v-if="draftNotice && !draftWarning" class="review-autosave-badge" role="note" tone="neutral" :label="savedLabel" :title="draftNotice" />
      <GcFormField v-if="issueRepository?.reviewing.value && issueRepository.repositoryTabs.value.length" class="review-issue-repository" :label="issueCopy.reviewRepository">
        <GcSelect v-model="selectedIssueRepository">
          <option value="">{{ issueCopy.noAssociation }}</option>
          <option v-for="tab in issueRepository.repositoryTabs.value" :key="tab.id" :value="tab.repoPath">{{ tab.label }}</option>
        </GcSelect>
      </GcFormField>
    </div>
    <div v-if="detail && draftWarning && draftNotice" class="review-draft-warning" role="status">
      {{ draftNotice }}
      <GcButton v-if="draftCanLink" @click="emit('linkRepository')">{{ REVIEW_ANALYSIS_COPY.linkLocalRepository }}</GcButton>
    </div>
    <details v-if="detail?.request.body" class="review-description">
      <summary>{{ copy.description }}</summary>
      <div class="review-description-body"><GcIssueText :text="detail.request.body" /></div>
    </details>
  </header>
</template>

<style scoped>
.review-header {
  flex: none;
  padding: var(--gc-size-10) var(--gc-size-16);
  border-bottom: var(--gc-size-1) solid var(--gc-bd);
  background: var(--gc-elev);
}
.review-identity { display: flex; align-items: center; gap: var(--gc-size-12); }
.review-title {
  display: flex;
  flex: 1;
  min-width: 0;
  align-items: baseline;
  gap: var(--gc-size-8);
  font-size: var(--gc-size-16);
  line-height: 1.3;
  font-weight: 650;
}
.review-title-text { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
a { color: var(--gc-ac); font-size: var(--gc-size-12); }
.review-head-oid { display: inline-flex; align-items: center; gap: var(--gc-size-4); }
.review-number, .review-meta, .review-supporting-meta { color: var(--gc-tx3); }
.review-number { font-family: var(--gc-font-mono); font-variant-numeric: tabular-nums; }
.review-meta { display: flex; align-items: center; flex-wrap: wrap; gap: var(--gc-size-4); margin-top: var(--gc-size-4); font-size: var(--gc-size-11_5); }
.review-supporting-meta {
  display: flex;
  flex-wrap: wrap;
  gap: var(--gc-size-6) var(--gc-size-16);
  margin-top: var(--gc-size-4);
  font-size: var(--gc-size-10_5);
}
.review-supporting-meta code { font-family: var(--gc-font-mono); }
.review-draft-warning { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: var(--gc-size-12); margin-top: var(--gc-size-10); padding: var(--gc-size-10) var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-amber); border-radius: var(--gc-size-6); background: var(--gc-panel); color: var(--gc-tx); font-size: var(--gc-size-12); }
.review-issue-repository { display: flex; align-items: center; gap: var(--gc-size-4); color: var(--gc-tx3); }
.review-issue-repository select {
  max-width: var(--gc-size-180);
  background: var(--gc-bg);
  color: var(--gc-tx);
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-4);
}
.review-description { margin-top: var(--gc-size-8); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.review-description summary { cursor: pointer; color: var(--gc-tx3); }
.review-description-body {
  max-height: var(--gc-size-150);
  margin-top: var(--gc-size-8);
  overflow: auto;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
@media (max-width: 700px) {
  .review-identity { align-items: flex-start; flex-direction: column; }
  .review-header { padding-inline: var(--gc-size-10); }
}
</style>
