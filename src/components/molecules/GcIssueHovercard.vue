<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import GcIssueTrackerAvatar from '@/components/atoms/GcIssueTrackerAvatar.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcIssueFields from '@/components/molecules/GcIssueFields.vue'
import GcIssueDetailSections from '@/components/molecules/GcIssueDetailSections.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { computed, onBeforeUnmount, watch } from 'vue'
import type { IssueSource } from '@/types/generated/bindings'
import type { IssueHoverTarget } from '@/composables/useIssueHovercard'
import type { IssueHoverOutcome } from '@/composables/useIssueHovercard'
import { ISSUE_HOVER, ISSUE_HOVER_COPY as copy } from '@/constants/issueHover'
import { relativeLong } from '@/composables/useRelativeTime'
import { ISSUE_RELATION_SOURCE_IDS, REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'
import { PR_CHECK_FAILURE_STATES, PR_CHECK_NEUTRAL_STATES, PR_CHECK_SUCCESS_STATES,
  PR_DASHBOARD_COPY, PR_REVIEW_DECISION_COPY, PR_REVIEW_DECISION_TONE, PR_STATE_COPY, PR_STATE_TONE } from '@/constants/pullRequestDashboard'

import { useHovercardPlacement } from '@/composables/useHovercardPlacement'

const props = withDefaults(defineProps<{ id: string; target: IssueHoverTarget; loading: boolean; outcome: IssueHoverOutcome | null; pinned?: boolean; avatarUrls?: Readonly<Record<string, string>> }>(), { pinned: false })
const emit = defineEmits<{ open: [reference: { connectionId: string; issueId: string }]; dismiss: []; close: [restoreFocus?: boolean]; enter: []; leave: [event: MouseEvent | FocusEvent]; element: [element: HTMLElement | null]; avatarError: [assetId: string]; avatarLoad: [assetId: string] }>()
const { panel, left, top, width, maximumHeight, ready, update } = useHovercardPlacement(() => props.target.anchor, () => emit('dismiss'))
const issue = computed(() => props.outcome?.kind === 'found' ? props.outcome.issue : null)
const issueReference = computed(() => issue.value === null ? props.target.reference : { connectionId: issue.value.connectionId, issueId: issue.value.issueId })
const providerIssue = computed(() => props.outcome?.kind === 'provider' ? props.outcome.issue : null)
const pullRequest = computed(() => props.outcome?.kind === 'pullRequest' ? props.outcome : null)
const reviewSummary = computed(() => {
  const value = pullRequest.value
  if (value === null) return null
  if (value.reviewDecision !== null) return {
    tone: PR_REVIEW_DECISION_TONE[value.reviewDecision], label: PR_REVIEW_DECISION_COPY[value.reviewDecision],
  }
  return value.diagnostics.some(diagnostic => diagnostic.kind === 'approvals') ? null
    : { tone: 'neutral' as const, label: PR_DASHBOARD_COPY.noReviewDecision }
})
const checksSummary = computed(() => {
  const value = pullRequest.value
  if (value === null || value.checks === null || value.statuses === null
    || value.checks.nextCursor !== null || value.statuses.nextCursor !== null
    || value.checks.diagnostics.length > 0 || value.statuses.diagnostics.length > 0) return null
  const checks = [...value.checks.items, ...value.statuses.items]
  const success = checks.filter(check => PR_CHECK_SUCCESS_STATES.has(check.conclusion ?? check.status)).length
  const failure = checks.filter(check => PR_CHECK_FAILURE_STATES.has(check.conclusion ?? check.status)).length
  const neutral = checks.filter(check => PR_CHECK_NEUTRAL_STATES.has(check.conclusion ?? check.status)).length
  const pending = checks.length - success - failure - neutral
  return neutral > 0 ? PR_DASHBOARD_COPY.checksSummaryWithNeutral(success, failure, neutral, pending)
    : PR_DASHBOARD_COPY.checksSummary(success, failure, pending)
})
function age(value: number): string {
  return relativeLong(Math.floor(value / MILLISECONDS_PER_SECOND), Date.now())
}
function sourceName(source: IssueSource): string {
  return source === ISSUE_RELATION_SOURCE_IDS.github ? REPOSITORY_ISSUES_COPY.github : source === ISSUE_RELATION_SOURCE_IDS.gitlab ? REPOSITORY_ISSUES_COPY.gitlab : source === ISSUE_RELATION_SOURCE_IDS.jira ? REPOSITORY_ISSUES_COPY.jira : REPOSITORY_ISSUES_COPY.youtrack
}
watch(panel, element => {
  emit('element', element)
}, { flush: 'post' })
watch(() => [props.target, props.outcome, props.loading], () => { void update() }, { flush: 'post' })
onBeforeUnmount(() => { emit('element', null) })
</script>

<template>
  <GcPopover v-if="!loading && (issue || providerIssue || pullRequest || outcome?.kind === 'providerLink' || outcome?.kind === 'sourcePicker')"
      :label="copy.label" :aria-label="copy.label" :anchor="target.anchor" :restore-focus="false" @element="panel = $event" @close="emit('close', $event)"
      :id="id" data-issue-hovercard
      class="text-gc-12 text-tx focus-visible:outline focus-visible:outline-ac"
      :style="{ position: 'fixed', zIndex: ISSUE_HOVER.layer, left: `${left}px`, top: `${top}px`, width: `${width}px`, maxHeight: `${maximumHeight}px`, overflow: 'auto', overflowWrap: 'anywhere', visibility: ready ? 'visible' : 'hidden' }"
      @mouseenter="emit('enter')" @focusin="emit('enter')" @mouseleave="emit('leave', $event)" @focusout="emit('leave', $event)">
      <header class="flex items-center gap-gc-8 border-b border-bd px-gc-14 py-gc-10">
        <span class="flex h-8 w-8 shrink-0 items-center justify-center rounded-gc-6 bg-acbg font-semibold text-ac2" aria-hidden="true"><GcIcon v-if="pullRequest" name="pullRequests" size="utility" /><GcIssueTrackerAvatar v-else :url="issue?.project.icon ? avatarUrls?.[issue.project.icon.assetId] : null" :label="issue?.project.key ?? target.reference.issueId" @image-error="issue?.project.icon && emit('avatarError', issue.project.icon.assetId)" @image-load="issue?.project.icon && emit('avatarLoad', issue.project.icon.assetId)" /></span>
        <div class="min-w-0 flex-1"><strong class="text-ac2">{{ target.reference.issueId }}</strong><p v-if="issue" class="truncate text-gc-11 text-tx3">{{ issue.project.name }}</p></div>
        <span v-if="pinned" data-hovercard-pin role="img" :aria-label="copy.pinned" class="text-ac2"><GcIcon name="pin" size="utility" /></span>
        <GcButton size="iconSmall" variant="mutedIcon" type="button" :aria-label="copy.close" @click="emit('close')"><GcIcon name="x" aria-hidden="true" /></GcButton>
      </header>
      <div v-if="issue && !loading" class="space-y-gc-12 p-gc-14">
        <h3 class="text-gc-14 font-semibold leading-relaxed">{{ issue.summary }}</h3>
        <GcIssueDetailSections :issue="issue" variant="compact" :labels="{ ...REPOSITORY_ISSUES_COPY, ...copy }" :age-label="age" :source-label="sourceName">
          <GcIssueFields :issue="issue" :avatar-urls="avatarUrls" @avatar-error="emit('avatarError', $event)" @avatar-load="emit('avatarLoad', $event)" />
        </GcIssueDetailSections>
        <GcButton size="action" variant="outlineAccent" type="button" data-ui="issue-hover.open" @click="emit('open', issueReference)"><span class="inline-flex items-center gap-gc-4">{{ copy.open }}<GcIcon name="externalLink" aria-hidden="true" size="utility" /></span></GcButton>
      </div>
      <div v-else-if="providerIssue && !loading" class="space-y-gc-12 p-gc-14">
        <h3 class="text-gc-14 font-semibold">{{ providerIssue.title }}</h3>
        <p>{{ providerIssue.source === ISSUE_RELATION_SOURCE_IDS.github ? REPOSITORY_ISSUES_COPY.github : REPOSITORY_ISSUES_COPY.gitlab }}</p>
        <GcIssueFields :issue="providerIssue" />
        <GcIssueDetailSections :issue="providerIssue" variant="compact" :labels="{ ...REPOSITORY_ISSUES_COPY, ...copy }" :age-label="age" :source-label="sourceName">
          <template #before-linked-pull-requests>
            <div v-if="providerIssue.details?.linkedIssues?.length"><p class="text-gc-10 text-tx3">{{ copy.linkedIssues }}</p><ul><li v-for="link in providerIssue.details?.linkedIssues ?? []" :key="link.id">{{ sourceName(link.source) }} · {{ link.title }}</li></ul></div>
          </template>
        </GcIssueDetailSections>
        <GcButton size="content" variant="ghost" type="button" data-ui="issue-hover.open" @click="emit('open', target.reference)">{{ copy.open }}</GcButton>
      </div>
      <div v-else-if="pullRequest" class="space-y-gc-12 p-gc-14" data-ui="issue-hover.pull-request">
        <h3 class="text-gc-14 font-semibold">{{ pullRequest.request.title }}</h3>
        <div class="flex flex-wrap items-center gap-gc-6">
          <GcStatusPill :tone="PR_STATE_TONE[pullRequest.request.state]" :label="PR_STATE_COPY[pullRequest.request.state]" />
          <GcStatusPill v-if="pullRequest.request.draft" tone="neutral" :label="PR_DASHBOARD_COPY.draft" />
          <GcStatusPill v-if="reviewSummary" :tone="reviewSummary.tone" :label="reviewSummary.label" />
        </div>
        <p class="text-tx3">{{ pullRequest.request.author }}</p>
        <div class="flex items-center gap-gc-6"><GcBranchChip :name="pullRequest.request.sourceBranch" /><span aria-hidden="true">→</span><GcBranchChip :name="pullRequest.request.targetBranch" /></div>
        <p v-if="checksSummary" data-ui="issue-hover.checks" class="text-tx3">{{ checksSummary }}</p>
        <GcButton size="content" variant="ghost" type="button" data-ui="issue-hover.open" @click="emit('open', target.reference)">{{ copy.openPullRequest }}</GcButton>
      </div>
      <div v-else-if="outcome?.kind === 'providerLink' && !loading" class="p-gc-14">
        <GcButton size="content" variant="ghost" type="button" data-ui="issue-hover.open" @click="emit('open', target.reference)">{{ copy.open }}</GcButton>
      </div>
      <div v-else-if="outcome?.kind === 'sourcePicker' && !loading" class="space-y-gc-8 p-gc-14">
        <p>{{ copy.chooseSource }}</p>
        <GcButton size="action" variant="outlineAccent" v-for="source in outcome.sources" :key="source.issue.connectionId" type="button" data-ui="issue-hover.open"
          class="block"
          @click="emit('open', { connectionId: source.issue.connectionId, issueId: source.issue.issueId })">{{ source.label }} · {{ source.issue.summary }}</GcButton>
      </div>
  </GcPopover>
</template>
