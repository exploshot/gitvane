<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcIssueTrackerAvatar from '@/components/atoms/GcIssueTrackerAvatar.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import { relativeLong } from '@/composables/useRelativeTime'
import type { IssueReference } from '@/composables/issueReferences'
import { ISSUE_ASSETS } from '@/constants/issueAssets'
import { ISSUE_HOVER_COPY as copy, TRACKER_COLOR_CHANNEL_MAX } from '@/constants/issueHover'
import { UI_LOCALE } from '@/constants/locale'

import type { ProviderIssue, TrackerColor, TrackerIssuePreview } from '@/types/generated/bindings'
import { computed } from 'vue'

const props = defineProps<{ issue: TrackerIssuePreview | ProviderIssue; avatarUrls?: Readonly<Record<string, string>> }>()
const emit = defineEmits<{ avatarError: [assetId: string]; avatarLoad: [assetId: string] }>()
const tracker = computed(() => 'issueId' in props.issue ? props.issue : null)
const provider = computed(() => 'number' in props.issue ? props.issue : null)
const fields = computed(() => tracker.value === null ? [] : [
  { label: copy.type, value: tracker.value.issueType },
  { label: copy.state, value: tracker.value.state },
  { label: copy.priority, value: tracker.value.priority },
])
function color(value: TrackerColor | null): string | undefined {
  if (value === null || ![value.red, value.green, value.blue].every(channel => Number.isInteger(channel) && channel >= 0 && channel <= TRACKER_COLOR_CHANNEL_MAX)) return undefined
  return `rgb(${value.red}, ${value.green}, ${value.blue})`
}
function date(value: number): string {
  const date = new Date(value)
  if (!Number.isSafeInteger(value) || !Number.isFinite(date.getTime())) return copy.invalidDate
  return new Intl.DateTimeFormat(UI_LOCALE, { dateStyle: 'medium', timeZone: 'UTC' }).format(date)
}
function age(value: number): string {
  return relativeLong(Math.floor(value / MILLISECONDS_PER_SECOND), Date.now())
}
function linkedReference(issueId: string, connectionId: string): IssueReference {
  return { kind: 'tracker', issueId, connectionId, repository: null, start: 0, end: issueId.length }
}
</script>

<template>
  <div data-issue-fields class="space-y-gc-12 text-gc-11 text-tx2">
    <template v-if="tracker">
      <dl class="grid grid-cols-2 gap-gc-8">
        <template v-for="field in fields" :key="field.label">
          <div v-if="field.value" class="space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ field.label }}</dt><dd class="flex items-center gap-gc-5"><span v-if="color(field.value.color)" class="h-2 w-2 rounded-full" :style="{ backgroundColor: color(field.value.color) }" aria-hidden="true" />{{ field.value.name }}</dd></div>
        </template>
      </dl>
      <div><p class="mb-gc-6 text-gc-10 text-tx3">{{ copy.assignees }}</p><p v-if="tracker.assignees.length === 0" class="text-tx2">{{ copy.unassigned }}</p>
        <ul v-else class="flex flex-wrap gap-gc-8"><li v-for="(assignee, index) in tracker.assignees" :key="assignee.login" class="flex items-center gap-gc-5"><span aria-hidden="true" class="flex h-6 w-6 items-center justify-center rounded-full bg-elev text-gc-10 text-ac2"><GcIssueTrackerAvatar :url="index < ISSUE_ASSETS.assigneeAvatars && assignee.avatar ? avatarUrls?.[assignee.avatar.assetId] : null" :label="assignee.name ?? assignee.login" @image-error="assignee.avatar && emit('avatarError', assignee.avatar.assetId)" @image-load="assignee.avatar && emit('avatarLoad', assignee.avatar.assetId)" /></span><span>{{ assignee.name ?? assignee.login }}</span></li></ul>
      </div>
      <dl v-if="tracker.dueDateMillis !== null || tracker.resolvedAtMillis !== null" class="flex flex-wrap gap-gc-12">
        <div v-if="tracker.dueDateMillis !== null"><dt class="text-tx3">{{ copy.due }}</dt><dd>{{ date(tracker.dueDateMillis) }}</dd></div>
        <div v-if="tracker.resolvedAtMillis !== null"><dt class="text-tx3">{{ copy.resolved }}</dt><dd>{{ date(tracker.resolvedAtMillis) }}</dd></div>
      </dl>
      <dl v-if="tracker.reporter || tracker.createdAtMillis !== null || tracker.updatedAtMillis !== null" class="grid grid-cols-2 gap-gc-8">
        <div v-if="tracker.reporter"><dt class="text-tx3">{{ copy.reporter }}</dt><dd>{{ tracker.reporter.name ?? tracker.reporter.login }}</dd></div>
        <div v-if="tracker.createdAtMillis !== null"><dt class="text-tx3">{{ copy.created }}</dt><dd>{{ age(tracker.createdAtMillis) }}</dd></div>
        <div v-if="tracker.updatedAtMillis !== null"><dt class="text-tx3">{{ copy.updated }}</dt><dd>{{ age(tracker.updatedAtMillis) }}</dd></div>
      </dl>
      <div v-if="tracker.labels.length"><p class="mb-gc-4 text-gc-10 text-tx3">{{ copy.tags }}</p><ul class="flex flex-wrap gap-gc-5"><li v-for="tag in tracker.labels" :key="tag"><GcStatusPill tone="neutral" :label="tag" /></li></ul></div>
      <div v-if="tracker.linkedIssues.length"><p class="mb-gc-4 text-gc-10 text-tx3">{{ copy.linkedIssues }}</p><ul class="space-y-gc-4"><li v-for="linked in tracker.linkedIssues" :key="`${linked.linkType}:${linked.issueId}`"><span class="text-tx3">{{ linked.linkType }} · </span><GcIssueText :text="linked.issueId" :reference="linkedReference(linked.issueId, tracker.connectionId)" /> {{ linked.summary }}<span v-if="linked.state" class="text-tx3"> · {{ linked.state.name }}</span><span v-else-if="linked.resolvedAtMillis !== null" class="text-tx3"> · {{ copy.resolved }}</span></li></ul></div>
      <dl v-if="tracker.subtaskProgress || tracker.estimateMinutes !== null || tracker.spentMinutes !== null || tracker.commentCount !== null || tracker.latestComment" class="grid grid-cols-2 gap-gc-8">
        <div v-if="tracker.subtaskProgress"><dt class="text-tx3">{{ copy.subtasks }}</dt><dd>{{ copy.progress(tracker.subtaskProgress.resolved, tracker.subtaskProgress.total) }}</dd></div>
        <div v-if="tracker.estimateMinutes !== null"><dt class="text-tx3">{{ copy.estimate }}</dt><dd>{{ copy.minutes(tracker.estimateMinutes) }}</dd></div>
        <div v-if="tracker.spentMinutes !== null"><dt class="text-tx3">{{ copy.spent }}</dt><dd>{{ copy.minutes(tracker.spentMinutes) }}</dd></div>
        <div v-if="tracker.commentCount !== null"><dt class="text-tx3">{{ copy.comments }}</dt><dd>{{ tracker.commentCount }}</dd></div>
        <div v-if="tracker.latestComment"><dt class="text-tx3">{{ copy.latestComment }}</dt><dd><template v-if="tracker.latestComment.author">{{ tracker.latestComment.author.name ?? tracker.latestComment.author.login }} · </template>{{ age(tracker.latestComment.createdAtMillis) }}</dd></div>
      </dl>
    </template>
    <template v-else-if="provider">
      <dl class="grid grid-cols-2 gap-gc-8">
        <div><dt class="text-tx3">{{ copy.state }}</dt><dd>{{ provider.state }}</dd></div>
        <div><dt class="text-tx3">{{ copy.reporter }}</dt><dd>{{ provider.author }}</dd></div>
        <div v-if="provider.updatedAtMillis !== null"><dt class="text-tx3">{{ copy.updated }}</dt><dd>{{ age(provider.updatedAtMillis) }}</dd></div>
      </dl>
      <div><p class="mb-gc-6 text-gc-10 text-tx3">{{ copy.assignees }}</p><p v-if="provider.assignees.length === 0">{{ copy.unassigned }}</p><ul v-else class="flex flex-wrap gap-gc-8"><li v-for="assignee in provider.assignees" :key="assignee">{{ assignee }}</li></ul></div>
      <div v-if="provider.labels.length"><p class="mb-gc-4 text-gc-10 text-tx3">{{ copy.tags }}</p><ul class="flex flex-wrap gap-gc-5"><li v-for="tag in provider.labels" :key="tag"><GcStatusPill tone="neutral" :label="tag" /></li></ul></div>
      <dl v-if="provider.commentCount !== null"><div><dt class="text-tx3">{{ copy.comments }}</dt><dd>{{ provider.commentCount }}</dd></div></dl>
    </template>
  </div>
</template>
