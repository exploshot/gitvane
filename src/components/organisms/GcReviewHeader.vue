<script setup lang="ts">
import { computed, inject } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import GcReviewModeTabs from '@/components/molecules/GcReviewModeTabs.vue'
import { REVIEW_ISSUE_REPOSITORY_CONTEXT } from '@/composables/reviewIssueRepository'
import { ISSUE_TRACKER_COPY as issueCopy } from '@/constants/issueTracker'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { REVIEW_ANALYSIS_COPY, REVIEW_RECOVERY_COPY } from '@/constants/reviewAnalysis'
import type { ReviewMode } from '@/constants/reviewAnalysis'
import { LOCAL_PULL_REQUEST_COPY, shortLocalOid } from '@/constants/localPullRequests'
import { REVIEW_DIFF_COPY } from '@/constants/reviewDiff'
import { PREVIEW_COPY } from '@/constants/preview'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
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
const emit = defineEmits<{ refresh: []; analyze: []; recover: []; preview: []; linkRepository: []; 'update:mode': [mode: ReviewMode] }>()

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
        <span class="review-title-text"><GcIssueText :text="title" /></span>
      </h2>
      <div class="review-header-actions">
        <GcButton v-if="detail" data-ui="preview.action" @click="emit('preview')">{{ PREVIEW_COPY.action }}</GcButton>
        <GcMenuButton :label="REVIEW_DIFF_COPY.actions" :disabled="busy || submitting" trigger-class="rounded-gc-4 border border-bd p-gc-6 text-tx3 hover:bg-elev hover:text-tx">
          <GcIcon name="moreHorizontal" />
          <template #panel>
            <button type="button" role="menuitem" class="review-menu-item" :disabled="busy || submitting" @click="emit('refresh')">{{ copy.refresh }}</button>
            <button v-if="detail && canAnalyze" type="button" role="menuitem" class="review-menu-item" :disabled="busy || analyzing" @click="emit('analyze')">{{ REVIEW_ANALYSIS_COPY.analyze }}</button>
            <button v-if="canRecover" type="button" role="menuitem" class="review-menu-item" :disabled="recovering" data-review-recover @click="emit('recover')">
              {{ recovering ? REVIEW_RECOVERY_COPY.syncing : REVIEW_RECOVERY_COPY.syncAndRetry }}
            </button>
            <a v-if="detail" role="menuitem" class="review-menu-item" :href="detail.request.webUrl" target="_blank" rel="noopener noreferrer">{{ copy.openProvider }}</a>
            <slot name="actions" />
          </template>
        </GcMenuButton>
      </div>
    </div>
    <GcReviewModeTabs v-if="detail" class="review-header-tabs" :mode="mode" :plan-ready="planReady" :working="working" @update:mode="emit('update:mode', $event)" />
    <p v-if="detail" class="review-meta">
      {{ detail.request.author }} · <GcIssueText :text="detail.request.sourceBranch" /> → {{ detail.request.targetBranch }}
      <span v-if="detail.request.draft"> · {{ copy.draft }}</span><span v-if="detail.request.fromFork"> · {{ copy.fork }}</span>
    </p>
    <p v-else-if="localRecord" class="review-meta">
      {{ localComparison }} · <span class="review-state-badge">{{ LOCAL_PULL_REQUEST_COPY.state[localRecord.state] }}</span>
    </p>
    <div class="review-supporting-meta">
      <span v-if="detail" class="review-head-oid">{{ copy.head }} <GcOidToken :oid="detail.request.headOid" /></span>
      <span v-else-if="localRecord">{{ LOCAL_PULL_REQUEST_COPY.baseLabel }} <code>{{ shortLocalOid(localRecord.base_oid) }}</code></span>
      <span v-if="localRecord">{{ LOCAL_PULL_REQUEST_COPY.headLabel }} <code>{{ shortLocalOid(localRecord.head_oid) }}</code></span>
      <span v-if="draftNotice && !draftWarning" role="note" class="review-autosave-badge" :title="draftNotice">{{ draftNotice === REVIEW_DRAFT_COPY.persisted ? REVIEW_DRAFT_COPY.saved : REVIEW_DRAFT_COPY.sessionOnly }}</span>
      <label v-if="issueRepository?.reviewing.value && issueRepository.repositoryTabs.value.length" class="review-issue-repository">
        {{ issueCopy.reviewRepository }}
        <select v-model="selectedIssueRepository">
          <option value="">{{ issueCopy.noAssociation }}</option>
          <option v-for="tab in issueRepository.repositoryTabs.value" :key="tab.id" :value="tab.repoPath">{{ tab.label }}</option>
        </select>
      </label>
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
.review-menu-item { display: block; width: 100%; padding: var(--gc-size-6) var(--gc-size-8); border-radius: var(--gc-size-4); color: var(--gc-tx2); text-align: left; white-space: nowrap; }
.review-menu-item:hover:not(:disabled) { background: var(--gc-elev); color: var(--gc-tx); }
.review-menu-item:disabled { opacity: var(--gc-opacity-disabled); }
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
.review-autosave-badge { border-radius: var(--gc-size-8); background: var(--gc-elev2); padding: var(--gc-size-2) var(--gc-size-8); }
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
