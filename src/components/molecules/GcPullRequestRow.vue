<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import type { IssueHoverScope } from '@/composables/useIssueHovercard'
import { PR_REVIEW_DECISION_COPY, PR_REVIEW_DECISION_DEFAULT, PR_REVIEW_DECISION_TONE } from '@/constants/pullRequestDashboard'
import { PR_INBOX_CI_FAILURE_STATES, PR_INBOX_COPY as copy } from '@/constants/pullRequestInbox'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import type { LocalPullRequestRecord, PrInboxRow } from '@/types/generated/bindings'

defineProps<{ provider?: PrInboxRow; local?: LocalPullRequestRecord; updatedLabel?: string; issueScope?: IssueHoverScope | null }>()
defineEmits<{ open: [] }>()
</script>

<template>
  <GcListRow :full-title="provider?.pullRequest.title ?? local?.title ?? ''" as="div" role="button" data-ui="pr-inbox.row" density="compact" @click="$emit('open')">
    <template #leading><span class="pr-number">{{ provider ? `#${provider.pullRequest.number}` : '' }}</span></template>
    <template #title><span class="pr-title"><GcIssueText :text="provider?.pullRequest.title ?? local?.title ?? ''" :scope="issueScope" /></span></template>
    <template #subtitle><span class="pr-meta">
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
          <GcStatusPill data-ui="pr-inbox.local-badge" tone="neutral" :label="LOCAL_PULL_REQUEST_COPY.localBadge" />
          <span><GcOidToken :oid="local.base_oid" mode="short" /> → <GcOidToken :oid="local.head_oid" mode="short" /></span>
        </template>
      </span></template>
    <template #meta><span class="pr-statuses">
      <template v-if="provider">
        <GcStatusPill v-if="provider.pullRequest.reviewDecision !== null && provider.pullRequest.reviewDecision !== PR_REVIEW_DECISION_DEFAULT" :tone="PR_REVIEW_DECISION_TONE[provider.pullRequest.reviewDecision]" :label="PR_REVIEW_DECISION_COPY[provider.pullRequest.reviewDecision]" data-ui="pr-inbox.review-state" />
        <GcStatusPill v-if="provider.isDraft" tone="neutral" :label="copy.draft" data-ui="pr-inbox.draft-state" />
      </template>
      <GcStatusPill v-else-if="local" tone="neutral" :label="LOCAL_PULL_REQUEST_COPY.state[local.state]" />
    </span></template>
  </GcListRow>
</template>

<style scoped>
.pr-number { width: var(--gc-size-44); flex: none; color: var(--gc-tx3); font-family: var(--gc-font-mono); font-size: var(--gc-size-11_5); }
.pr-title { font-size: var(--gc-size-12); font-weight: 550; }
.pr-meta { display: flex; min-width: 0; gap: var(--gc-size-10); overflow: hidden; color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
.pr-meta span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.pr-ci-failed { color: var(--gc-red); }
.pr-statuses { display: flex; align-items: center; gap: var(--gc-size-5); }
</style>
