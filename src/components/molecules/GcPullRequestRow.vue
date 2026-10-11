<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { PR_REVIEW_DECISION_COPY, PR_REVIEW_DECISION_DEFAULT, PR_REVIEW_DECISION_TONE } from '@/constants/pullRequestDashboard'
import { PR_INBOX_CI_FAILURE_STATES, PR_INBOX_COPY as copy } from '@/constants/pullRequestInbox'
import { LOCAL_PULL_REQUEST_COPY, shortLocalOid } from '@/constants/localPullRequests'
import type { LocalPullRequestRecord, PrInboxRow } from '@/types/generated/bindings'

defineProps<{ provider?: PrInboxRow; local?: LocalPullRequestRecord; updatedLabel?: string }>()
defineEmits<{ open: [] }>()
</script>

<template>
  <GcButton unstyled data-ui="pr-inbox.row" class="pr-row" @click="$emit('open')">
    <span class="pr-number">{{ provider ? `#${provider.pullRequest.number}` : '' }}</span>
    <span class="pr-copy">
      <span class="pr-title" :title="provider?.pullRequest.title ?? local?.title">{{ provider?.pullRequest.title ?? local?.title }}</span>
      <span class="pr-meta">
        <template v-if="provider">
          <span data-ui="pr-inbox.repository">{{ provider.repositoryFullPath }}</span>
          <span>{{ provider.pullRequest.author ?? copy.unknownAuthor }}</span>
          <span v-if="provider.pullRequest.providerUpdatedAt !== null" data-ui="pr-inbox.updated">{{ updatedLabel }}</span>
          <span v-if="provider.ciStatus !== null" data-ui="pr-inbox.ci" :class="{ 'pr-ci-failed': PR_INBOX_CI_FAILURE_STATES.has(provider.ciStatus) }">{{ copy.ciStatus(provider.ciStatus) }}</span>
          <span v-if="provider.additions !== null && provider.deletions !== null" data-ui="pr-inbox.change-size">{{ copy.changeSize(provider.additions, provider.deletions) }}</span>
          <span v-else-if="provider.changeSizeTooLarge" data-ui="pr-inbox.change-size-too-large">{{ copy.changeSizeTooLarge }}</span>
          <span v-else-if="provider.changesCount !== null" data-ui="pr-inbox.file-count">{{ copy.fileCount(provider.changesCount) }}</span>
        </template>
        <template v-else-if="local">
          <span data-ui="pr-inbox.local-badge" class="pr-local-badge">{{ LOCAL_PULL_REQUEST_COPY.localBadge }}</span>
          <span>{{ shortLocalOid(local.base_oid) }} → {{ shortLocalOid(local.head_oid) }}</span>
        </template>
      </span>
    </span>
    <span class="pr-statuses">
      <template v-if="provider">
        <GcStatusPill v-if="provider.pullRequest.reviewDecision !== null && provider.pullRequest.reviewDecision !== PR_REVIEW_DECISION_DEFAULT" :tone="PR_REVIEW_DECISION_TONE[provider.pullRequest.reviewDecision]" :label="PR_REVIEW_DECISION_COPY[provider.pullRequest.reviewDecision]" data-ui="pr-inbox.review-state" />
        <GcStatusPill v-if="provider.isDraft" tone="draft" :label="copy.draft" data-ui="pr-inbox.draft-state" />
      </template>
      <GcStatusPill v-else-if="local" tone="draft" :label="LOCAL_PULL_REQUEST_COPY.state[local.state]" />
    </span>
  </GcButton>
</template>

<style scoped>
.pr-row { display: flex; align-items: center; gap: var(--gc-size-10); width: 100%; height: 100%; border: 0; border-bottom: var(--gc-size-1) solid var(--gc-bd); border-radius: 0; padding: var(--gc-size-7) var(--gc-size-14); text-align: left; font-weight: 400; }
.pr-row:hover { background: var(--gc-elev); }
.pr-number { width: var(--gc-size-44); flex: none; color: var(--gc-tx3); font-family: var(--gc-font-mono); font-size: var(--gc-size-11_5); }
.pr-copy { display: grid; min-width: 0; flex: 1; gap: var(--gc-size-3); }
.pr-title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-12); font-weight: 550; }
.pr-meta { display: flex; min-width: 0; gap: var(--gc-size-10); overflow: hidden; color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
.pr-meta span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.pr-ci-failed { color: var(--gc-red); }
.pr-local-badge { border-radius: var(--gc-size-10); background: var(--gc-elev2); padding: 0 var(--gc-size-6); color: var(--gc-tx2); }
.pr-statuses { display: flex; align-items: center; gap: var(--gc-size-5); }
</style>
