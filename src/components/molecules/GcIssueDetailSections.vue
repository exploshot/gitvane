<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import type { IssueSource, ProviderIssue, TrackerIssuePreview } from '@/types/generated/bindings'
import { computed, toRefs } from 'vue'

type Issue = TrackerIssuePreview | ProviderIssue
type LinkedPullRequest = { key: string; label: string }
type Labels = {
  description: string
  comments: string
  customFields: string
  linkedPullRequests: string
  noDescription: string
  descriptionExcerpt: string
  unknownAuthor: string
  noComments: string
  noCustomFields: string
  noLinkedPullRequests: string
}

const props = withDefaults(defineProps<{
  issue: Issue
  variant: 'compact' | 'full'
  ready?: boolean
  labels: Labels
  ageLabel: (createdAtMillis: number) => string
  sourceLabel: (source: IssueSource) => string
  relatedPullRequests?: LinkedPullRequest[]
}>(), { ready: true })
const { issue, variant, ready, labels, ageLabel, relatedPullRequests } = toRefs(props)

const tracker = (issue: Issue): issue is TrackerIssuePreview => 'issueId' in issue
const description = (issue: Issue): string | null => issue.details?.description
  ?? (tracker(issue) ? issue.descriptionExcerpt : issue.description)
  ?? null
const sourceName = (source: IssueSource): string => props.sourceLabel(source)
const compactSections = computed(() => tracker(issue.value) ? ['customFields', 'comments'] : ['comments', 'customFields'])
</script>

<template>
  <template v-if="variant === 'compact'">
    <div class="issue-detail-sections">
      <div v-if="description(issue)" class="space-y-gc-4">
        <p class="text-gc-10 text-tx3">{{ labels.description }}</p>
        <div data-issue-description class="text-gc-11 text-tx2" v-html="renderSafeMarkdown(description(issue) ?? '')" />
      </div>
      <div v-else-if="!tracker(issue)" class="space-y-gc-4">
        <p class="text-gc-10 text-tx3">{{ labels.description }}</p>
        <GcEmptyState icon="file" :line="labels.noDescription" />
      </div>
      <slot />
      <template v-for="section in compactSections" :key="section">
        <div v-if="section === 'comments' && (!tracker(issue) || issue.details?.comments)">
          <p class="text-gc-10 text-tx3">{{ labels.comments }}</p>
          <GcEmptyState v-if="issue.details?.comments?.length === 0" icon="messageSquare" :line="labels.noComments" />
          <ul v-else-if="issue.details?.comments"><li v-for="(comment, index) in issue.details?.comments ?? []" :key="index"><strong>{{ comment.author ?? labels.unknownAuthor }}</strong> · {{ ageLabel(comment.createdAtMillis) }}<div v-html="renderSafeMarkdown(comment.body)" /></li></ul>
        </div>
        <div v-if="section === 'customFields' && issue.details?.customFields?.length">
          <p class="text-gc-10 text-tx3">{{ labels.customFields }}</p>
          <dl><div v-for="field in issue.details?.customFields ?? []" :key="field.name"><dt>{{ field.name }}</dt><dd>{{ field.values.join(', ') }}</dd></div></dl>
        </div>
      </template>
      <slot name="before-linked-pull-requests" />
      <div v-if="issue.details?.linkedPullRequests?.length">
        <p class="text-gc-10 text-tx3">{{ labels.linkedPullRequests }}</p>
        <ul><li v-for="link in issue.details?.linkedPullRequests ?? []" :key="link.id">{{ sourceName(link.source) }} · {{ link.title }}</li></ul>
      </div>
    </div>
  </template>
  <template v-else>
    <div class="issue-detail-sections issue-detail-sections-full">
      <template v-if="ready">
        <section>
          <GcSectionHeader variant="eyebrow" as="h3" :title="labels.description" class="mb-gc-6" />
          <div v-if="description(issue)" data-issue-description v-html="renderSafeMarkdown(description(issue) ?? '')" />
          <GcEmptyState v-else icon="file" :line="labels.noDescription" />
          <p v-if="tracker(issue) && !issue.details?.description && issue.descriptionExcerpt">{{ labels.descriptionExcerpt }}</p>
        </section>
        <section>
          <GcSectionHeader variant="eyebrow" as="h3" :title="labels.comments" class="mb-gc-6" />
          <ul v-if="issue.details?.comments?.length" class="space-y-gc-8"><li v-for="(comment, index) in issue.details?.comments ?? []" :key="index"><strong>{{ comment.author ?? labels.unknownAuthor }}</strong> · {{ ageLabel(comment.createdAtMillis) }}<div v-html="renderSafeMarkdown(comment.body)" /></li></ul>
          <GcEmptyState v-else-if="issue.details?.comments || issue.commentCount === 0" icon="messageSquare" :line="labels.noComments" />
        </section>
        <section>
          <GcSectionHeader variant="eyebrow" as="h3" :title="labels.customFields" class="mb-gc-6" />
          <dl v-if="issue.details?.customFields?.length"><div v-for="field in issue.details?.customFields ?? []" :key="field.name"><dt>{{ field.name }}</dt><dd>{{ field.values.join(', ') }}</dd></div></dl>
          <GcEmptyState v-else-if="issue.details?.customFields" icon="file" :line="labels.noCustomFields" />
        </section>
      </template>
      <slot />
      <section v-if="ready">
        <GcSectionHeader variant="eyebrow" as="h3" :title="labels.linkedPullRequests" class="mb-gc-6" />
        <ul v-if="issue.details?.linkedPullRequests?.length || relatedPullRequests?.length">
          <li v-for="link in issue.details?.linkedPullRequests ?? []" :key="`${link.source}:${link.id}`">{{ sourceName(link.source) }} · {{ link.id }} · {{ link.title }}</li>
          <li v-for="pullRequest in relatedPullRequests ?? []" :key="pullRequest.key">{{ pullRequest.label }}</li>
        </ul>
        <GcEmptyState v-else-if="issue.details?.linkedPullRequests" icon="pullRequests" :line="labels.noLinkedPullRequests" />
      </section>
    </div>
  </template>
</template>

<style scoped>
.issue-detail-sections { display: grid; gap: var(--gc-size-12); }
.issue-detail-sections-full { gap: var(--gc-size-18); }
.issue-detail-sections-full p, .issue-detail-sections-full li { color: var(--gc-tx2); }
</style>
