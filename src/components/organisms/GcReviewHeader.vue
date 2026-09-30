<script setup lang="ts">
import { computed, inject } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import GcReviewModeTabs from '@/components/molecules/GcReviewModeTabs.vue'
import { REVIEW_ISSUE_REPOSITORY_CONTEXT } from '@/composables/reviewIssueRepository'
import { ISSUE_TRACKER_COPY as issueCopy } from '@/constants/issueTracker'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { REVIEW_ANALYSIS_COPY, REVIEW_RECOVERY_COPY } from '@/constants/reviewAnalysis'
import type { ReviewMode } from '@/constants/reviewAnalysis'
import { LOCAL_PULL_REQUEST_COPY, shortLocalOid } from '@/constants/localPullRequests'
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
  draftWarning?: boolean
  draftCanLink?: boolean
  recovering?: boolean
  canRecover?: boolean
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
  draftWarning: false,
  draftCanLink: false,
  recovering: false,
  canRecover: false,
})
const emit = defineEmits<{ back: []; refresh: []; analyze: []; recover: []; linkRepository: []; 'update:mode': [mode: ReviewMode] }>()

const issueRepository = inject(REVIEW_ISSUE_REPOSITORY_CONTEXT, null)
const title = computed(() => props.localRecord?.title ?? props.detail?.request.title ?? '')
const identity = computed(() => props.localRecord?.id ?? `#${props.detail?.request.number ?? ''}`)
const localComparison = computed(() => props.localRecord === null ? null
  : `${shortLocalOid(props.localRecord.base_oid)} → ${shortLocalOid(props.localRecord.head_oid)}`)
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
        <span class="review-title-text">{{ title }}</span>
      </h2>
      <div class="review-header-actions">
        <GcReviewModeTabs v-if="detail" :mode="mode" :plan-ready="planReady" :working="working" @update:mode="emit('update:mode', $event)" />
        <GcButton :disabled="submitting" @click="emit('back')">{{ copy.back }}</GcButton>
        <GcButton :disabled="busy || submitting" @click="emit('refresh')">{{ copy.refresh }}</GcButton>
        <GcButton v-if="detail && canAnalyze" :disabled="busy || analyzing" @click="emit('analyze')">{{ REVIEW_ANALYSIS_COPY.analyze }}</GcButton>
        <GcButton v-if="canRecover" :disabled="recovering" data-review-recover @click="emit('recover')">
          {{ recovering ? REVIEW_RECOVERY_COPY.syncing : REVIEW_RECOVERY_COPY.syncAndRetry }}
        </GcButton>
        <slot name="actions" />
        <a v-if="detail" :href="detail.request.webUrl" target="_blank" rel="noopener noreferrer">{{ copy.openProvider }}</a>
      </div>
    </div>
    <p v-if="detail" class="review-meta">
      {{ detail.request.author }} · {{ detail.request.sourceBranch }} → {{ detail.request.targetBranch }}
      <span v-if="detail.request.draft"> · {{ copy.draft }}</span><span v-if="detail.request.fromFork"> · {{ copy.fork }}</span>
    </p>
    <p v-else-if="localRecord" class="review-meta">
      {{ localComparison }} · <span class="review-state-badge">{{ LOCAL_PULL_REQUEST_COPY.state[localRecord.state] }}</span>
    </p>
    <div class="review-supporting-meta">
      <span v-if="detail">{{ copy.head }} <code>{{ detail.request.headOid }}</code></span>
      <span v-else-if="localRecord">{{ LOCAL_PULL_REQUEST_COPY.baseLabel }} <code>{{ shortLocalOid(localRecord.base_oid) }}</code></span>
      <span v-if="localRecord">{{ LOCAL_PULL_REQUEST_COPY.headLabel }} <code>{{ shortLocalOid(localRecord.head_oid) }}</code></span>
      <span v-if="draftNotice && !draftWarning" role="note">{{ draftNotice }}</span>
      <label v-if="issueRepository?.reviewing.value && issueRepository.repositoryTabs.value.length" class="review-issue-repository">
        {{ issueCopy.reviewRepository }}
        <select v-model="selectedIssueRepository">
          <option value="">{{ issueCopy.noAssociation }}</option>
          <option v-for="tab in issueRepository.repositoryTabs.value" :key="tab.id" :value="tab.repoPath">{{ tab.label }}</option>
        </select>
      </label>
    </div>
    <div v-if="detail && draftWarning && draftNotice" class="review-draft-warning" role="status">
      <span>{{ draftNotice }}</span>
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
.review-header-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: var(--gc-size-6);
  margin-left: auto;
}
.review-header-actions :deep(.stack-review) { padding: 0; }
a { color: var(--gc-ac); font-size: var(--gc-size-12); }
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
  .review-header-actions { justify-content: flex-start; margin-left: 0; }
  .review-header { padding-inline: var(--gc-size-10); }
}
</style>
