<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import { computed, inject } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { reportOidCopyFailure } from '@/composables/reportOidCopyFailure'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import GcReviewHeaderActions from '@/components/molecules/GcReviewHeaderActions.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import { REVIEW_ISSUE_REPOSITORY_CONTEXT } from '@/composables/reviewIssueRepository'
import { ISSUE_TRACKER_COPY as issueCopy } from '@/constants/issueTracker'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { REVIEW_ANALYSIS_COPY, REVIEW_RECOVERY_COPY, REVIEW_MODES, REVIEW_MODE_COPY, REVIEW_MODE_TABS_COPY } from '@/constants/reviewAnalysis'
import type { ReviewMode } from '@/constants/reviewAnalysis'
import { LOCAL_PULL_REQUEST_COPY, shortLocalOid } from '@/constants/localPullRequests'
import { REVIEW_DRAFT_COPY, REVIEW_DRAFT_SAVED_TIME_FORMAT, REVIEW_DRAFT_TIMESTAMP_MS } from '@/constants/reviewDrafts'
import { UI_LOCALE } from '@/constants/locale'
import type { LocalPullRequestRecord, ProviderReviewDetail } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  detail?: ProviderReviewDetail | null
  localRecord?: LocalPullRequestRecord | null
  mode: ReviewMode
  planReady?: boolean
  working?: boolean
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
  planReady: false,
  working: false,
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
const emit = defineEmits<{ refresh: []; analyze: []; recover: []; preview: []; review: []; discard: []; linkRepository: []; 'update:mode': [mode: ReviewMode] }>()

const issueRepository = inject(REVIEW_ISSUE_REPOSITORY_CONTEXT, null)
const title = computed(() => props.localRecord?.title ?? props.detail?.request.title ?? '')
const identity = computed(() => props.localRecord?.id ?? `#${props.detail?.request.number ?? ''}`)
const localComparison = computed(() => props.localRecord === null ? null
  : `${shortLocalOid(props.localRecord.base_oid)} → ${shortLocalOid(props.localRecord.head_oid)}`)
const savedLabel = computed(() => props.draftNotice === REVIEW_DRAFT_COPY.persisted && props.draftSavedAt !== null
  ? REVIEW_DRAFT_COPY.savedAt(new Intl.DateTimeFormat(UI_LOCALE, REVIEW_DRAFT_SAVED_TIME_FORMAT).format(new Date(props.draftSavedAt * REVIEW_DRAFT_TIMESTAMP_MS)))
  : props.draftNotice === REVIEW_DRAFT_COPY.persisted ? REVIEW_DRAFT_COPY.saved : REVIEW_DRAFT_COPY.sessionOnly)
const reviewTabs = computed(() => REVIEW_MODES.map(id => ({
  id, label: REVIEW_MODE_COPY[id], attributes: { 'data-review-mode': id },
  ariaLabel: REVIEW_MODE_TABS_COPY.select(REVIEW_MODE_COPY[id]),
  showHint: id === 'constellation',
  hint: id === 'constellation' ? (props.working ? REVIEW_MODE_TABS_COPY.working : props.planReady ? REVIEW_MODE_TABS_COPY.offer : null) : null,
})))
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
        <span class="review-title-text"><GcIssueText :text="title" /></span>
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
    <GcTabs v-if="detail" class="review-header-tabs" :model-value="mode" :tabs="reviewTabs"
      :label="REVIEW_MODE_TABS_COPY.label" @update:model-value="emit('update:mode', $event)" />
    <p v-if="detail" class="review-meta">
      {{ detail.request.author }} · <GcIssueText :text="detail.request.sourceBranch" /> → {{ detail.request.targetBranch }}
      <span v-if="detail.request.draft"> · {{ copy.draft }}</span><span v-if="detail.request.fromFork"> · {{ copy.fork }}</span>
    </p>
    <p v-else-if="localRecord" class="review-meta">
      {{ localComparison }} · <span class="review-state-badge">{{ LOCAL_PULL_REQUEST_COPY.state[localRecord.state] }}</span>
    </p>
    <div class="review-supporting-meta">
      <span v-if="detail" class="review-head-oid">{{ copy.head }} <GcOidToken @copy-error="reportOidCopyFailure" :oid="detail.request.headOid" /></span>
      <span v-else-if="localRecord">{{ LOCAL_PULL_REQUEST_COPY.baseLabel }} <code>{{ shortLocalOid(localRecord.base_oid) }}</code></span>
      <span v-if="localRecord">{{ LOCAL_PULL_REQUEST_COPY.headLabel }} <code>{{ shortLocalOid(localRecord.head_oid) }}</code></span>
      <GcStatusPill v-if="draftNotice && !draftWarning" role="note" tone="neutral" :label="savedLabel" :title="draftNotice" />
      <GcFormField v-if="issueRepository?.reviewing.value && issueRepository.repositoryTabs.value.length" class="review-issue-repository" :label="issueCopy.reviewRepository">
        
        <GcSelect v-model="selectedIssueRepository">
          <option value="">{{ issueCopy.noAssociation }}</option>
          <option v-for="tab in issueRepository.repositoryTabs.value" :key="tab.id" :value="tab.repoPath">{{ tab.label }}</option>
        </GcSelect>
      </GcFormField>
    </div>
    <div v-if="detail && draftWarning && draftNotice" class="review-draft-warning" role="status">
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
.review-identity :deep(.stack-review) { padding: 0; }
a { color: var(--gc-ac); font-size: var(--gc-size-12); }
.review-head-oid { display: inline-flex; align-items: center; gap: var(--gc-size-4); }
.review-number, .review-meta, .review-supporting-meta { color: var(--gc-tx3); }
.review-state-badge { color: var(--gc-tx2); font-weight: 600; }
.review-number { font-family: var(--gc-font-mono); font-variant-numeric: tabular-nums; }
.review-meta { margin-top: var(--gc-size-4); font-size: var(--gc-size-11_5); overflow-wrap: anywhere; }
.review-supporting-meta {
  display: flex;
  flex-wrap: wrap;
  gap: var(--gc-size-6) var(--gc-size-16);
  margin-top: var(--gc-size-4);
  font-size: var(--gc-size-10_5);
}
.review-supporting-meta code { font-family: var(--gc-font-mono); }
.review-header-tabs { margin-top: var(--gc-size-8); }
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
