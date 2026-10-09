<script setup lang="ts">
import GcIssueTrackerAvatar from '@/components/atoms/GcIssueTrackerAvatar.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { relativeLong } from '@/composables/useRelativeTime'
import type { IssueReference } from '@/composables/issueReferences'
import { ISSUE_ASSETS } from '@/constants/issueAssets'
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import type { IssueSource, TrackerColor } from '@/types/generated/bindings'
import type { IssueHoverTarget } from '@/composables/useIssueHovercard'
import type { IssueHoverOutcome } from '@/composables/useIssueHovercard'
import { ISSUE_HOVER, ISSUE_HOVER_COPY as copy } from '@/constants/issueHover'
import { ISSUE_RELATION_SOURCE_IDS, REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'
import { UI_LOCALE } from '@/constants/locale'
import { MILLISECONDS_PER_SECOND } from '@/constants/repositoryView'
import { hovercardPosition } from '@/composables/hovercardPosition'

const props = defineProps<{ id: string; target: IssueHoverTarget; loading: boolean; outcome: IssueHoverOutcome | null }>()
const emit = defineEmits<{ open: [reference: { connectionId: string; issueId: string }]; dismiss: []; close: []; enter: []; leave: [event: MouseEvent | FocusEvent]; element: [element: HTMLElement | null] }>()
const panel = ref<HTMLElement | null>(null)
const left = ref(ISSUE_HOVER.margin as number)
const top = ref(ISSUE_HOVER.margin as number)
const ready = ref(false)
const width = ref(ISSUE_HOVER.width as number)
const maximumHeight = ref(0)
const issue = computed(() => props.outcome?.kind === 'found' ? props.outcome.issue : null)
const issueReference = computed(() => issue.value === null ? props.target.reference : { connectionId: issue.value.connectionId, issueId: issue.value.issueId })
const providerIssue = computed(() => props.outcome?.kind === 'provider' ? props.outcome.issue : null)
const status = computed(() => props.outcome?.kind === 'notFound' ? copy.notFound : props.outcome?.kind === 'signInRequired' ? copy.signInRequired : copy.unavailable)
const fields = computed(() => issue.value === null ? [] : [
  { label: copy.type, value: issue.value.issueType }, { label: copy.state, value: issue.value.state }, { label: copy.priority, value: issue.value.priority },
])
function color(value: TrackerColor | null): string | undefined {
  if (value === null || ![value.red, value.green, value.blue].every(channel => Number.isInteger(channel) && channel >= 0 && channel <= 255)) return undefined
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
function linkedReference(issueId: string): IssueReference {
  return { kind: 'tracker', issueId, connectionId: issueReference.value.connectionId, repository: null, start: 0, end: issueId.length }
}
function sourceName(source: IssueSource): string {
  return source === ISSUE_RELATION_SOURCE_IDS.github ? REPOSITORY_ISSUES_COPY.github : source === ISSUE_RELATION_SOURCE_IDS.gitlab ? REPOSITORY_ISSUES_COPY.gitlab : REPOSITORY_ISSUES_COPY.youtrack
}
let positioning = 0
async function position(): Promise<void> {
  const run = ++positioning
  width.value = Math.max(0, Math.min(ISSUE_HOVER.width, window.innerWidth - ISSUE_HOVER.margin * 2))
  maximumHeight.value = Math.max(0, window.innerHeight - ISSUE_HOVER.margin * 2)
  await nextTick()
  if (run !== positioning || panel.value === null) return
  if (!props.target.anchor.isConnected) { emit('dismiss'); return }
  const anchor = props.target.anchor.getBoundingClientRect()
  const box = panel.value.getBoundingClientRect()
  const position = hovercardPosition(anchor, box, window.innerWidth, window.innerHeight)
  left.value = position.left
  top.value = position.top
  ready.value = true
}
let resize: ResizeObserver | null = null
watch(panel, element => {
  emit('element', element)
  resize?.disconnect()
  if (element !== null) { resize = new ResizeObserver(() => { void position() }); resize.observe(element); void position() }
}, { flush: 'post' })
watch(() => [props.target, props.outcome, props.loading], () => { void position() }, { flush: 'post' })
window.addEventListener('resize', position)
onBeforeUnmount(() => { positioning += 1; resize?.disconnect(); window.removeEventListener('resize', position); emit('element', null) })
</script>

<template>
  <Teleport to="body">
    <section :id="id" ref="panel" role="dialog" :aria-label="copy.label" :aria-busy="loading" tabindex="-1" data-issue-hovercard
      class="rounded-gc-8 border border-bd bg-panel text-gc-12 text-tx shadow-2xl focus-visible:outline focus-visible:outline-ac"
      :style="{ position: 'fixed', zIndex: ISSUE_HOVER.layer, left: `${left}px`, top: `${top}px`, width: `${width}px`, maxHeight: `${maximumHeight}px`, overflow: 'auto', overflowWrap: 'anywhere', visibility: ready ? 'visible' : 'hidden' }"
      @mouseenter="emit('enter')" @focusin="emit('enter')" @mouseleave="emit('leave', $event)" @focusout="emit('leave', $event)">
      <header class="flex items-center gap-gc-8 border-b border-bd px-gc-14 py-gc-10">
        <span class="flex h-8 w-8 shrink-0 items-center justify-center rounded-gc-6 bg-acbg font-semibold text-ac2" aria-hidden="true"><GcIssueTrackerAvatar :reference="issueReference" :asset="issue?.project.icon ?? null" :label="issue?.project.key ?? target.reference.issueId" /></span>
        <div class="min-w-0 flex-1"><strong class="text-ac2">{{ target.reference.issueId }}</strong><p v-if="issue" class="truncate text-gc-11 text-tx3">{{ issue.project.name }}</p></div>
        <button type="button" :aria-label="copy.close" class="rounded-gc-3 px-gc-6 py-gc-4 text-tx3 hover:bg-elev" @click="emit('close')"><GcIcon name="x" aria-hidden="true" /></button>
      </header>
      <div v-if="issue && !loading" class="space-y-gc-12 p-gc-14">
        <h3 class="text-gc-14 font-semibold leading-relaxed">{{ issue.summary }}</h3>
        <div v-if="issue.details?.description ?? issue.descriptionExcerpt" class="space-y-gc-4"><p class="text-gc-10 text-tx3">{{ copy.description }}</p><div data-issue-description class="text-gc-11 text-tx2" v-html="renderSafeMarkdown(issue.details?.description ?? issue.descriptionExcerpt ?? '')" /></div>
        <dl class="grid grid-cols-2 gap-gc-8">
          <template v-for="field in fields" :key="field.label">
            <div v-if="field.value" class="space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ field.label }}</dt><dd class="flex items-center gap-gc-5"><span v-if="color(field.value.color)" class="h-2 w-2 rounded-full" :style="{ backgroundColor: color(field.value.color) }" aria-hidden="true" />{{ field.value.name }}</dd></div>
          </template>
        </dl>
        <div><p class="mb-gc-6 text-gc-10 text-tx3">{{ copy.assignees }}</p><p v-if="issue.assignees.length === 0" class="text-tx2">{{ copy.unassigned }}</p>
          <ul v-else class="flex flex-wrap gap-gc-8"><li v-for="(assignee, index) in issue.assignees" :key="assignee.login" class="flex items-center gap-gc-5"><span aria-hidden="true" class="flex h-6 w-6 items-center justify-center rounded-full bg-elev text-gc-10 text-ac2"><GcIssueTrackerAvatar :reference="issueReference" :asset="index < ISSUE_ASSETS.assigneeAvatars ? assignee.avatar : null" :label="assignee.name ?? assignee.login" /></span><span>{{ assignee.name ?? assignee.login }}</span></li></ul>
        </div>
        <dl v-if="issue.dueDateMillis !== null || issue.resolvedAtMillis !== null" class="flex flex-wrap gap-gc-12 text-gc-11 text-tx2">
          <div v-if="issue.dueDateMillis !== null"><dt class="text-tx3">{{ copy.due }}</dt><dd>{{ date(issue.dueDateMillis) }}</dd></div>
          <div v-if="issue.resolvedAtMillis !== null"><dt class="text-tx3">{{ copy.resolved }}</dt><dd>{{ date(issue.resolvedAtMillis) }}</dd></div>
        </dl>
        <dl v-if="issue.reporter || issue.createdAtMillis !== null || issue.updatedAtMillis !== null" class="grid grid-cols-2 gap-gc-8 text-gc-11 text-tx2">
          <div v-if="issue.reporter"><dt class="text-tx3">{{ copy.reporter }}</dt><dd>{{ issue.reporter.name ?? issue.reporter.login }}</dd></div>
          <div v-if="issue.createdAtMillis !== null"><dt class="text-tx3">{{ copy.created }}</dt><dd>{{ age(issue.createdAtMillis) }}</dd></div>
          <div v-if="issue.updatedAtMillis !== null"><dt class="text-tx3">{{ copy.updated }}</dt><dd>{{ age(issue.updatedAtMillis) }}</dd></div>
        </dl>
        <div v-if="issue.labels.length"><p class="mb-gc-4 text-gc-10 text-tx3">{{ copy.tags }}</p><ul class="flex flex-wrap gap-gc-5"><li v-for="tag in issue.labels" :key="tag" class="rounded-gc-3 bg-elev px-gc-6 py-gc-2 text-gc-11">{{ tag }}</li></ul></div>
        <div v-if="issue.linkedIssues.length"><p class="mb-gc-4 text-gc-10 text-tx3">{{ copy.linkedIssues }}</p><ul class="space-y-gc-4"><li v-for="linked in issue.linkedIssues" :key="`${linked.linkType}:${linked.issueId}`" class="text-gc-11"><span class="text-tx3">{{ linked.linkType }} · </span><GcIssueText :text="linked.issueId" :reference="linkedReference(linked.issueId)" /> {{ linked.summary }}<span v-if="linked.state" class="text-tx3"> · {{ linked.state.name }}</span><span v-else-if="linked.resolvedAtMillis !== null" class="text-tx3"> · {{ copy.resolved }}</span></li></ul></div>
        <dl v-if="issue.subtaskProgress || issue.estimateMinutes !== null || issue.spentMinutes !== null || issue.commentCount !== null || issue.latestComment" class="grid grid-cols-2 gap-gc-8 text-gc-11 text-tx2">
          <div v-if="issue.subtaskProgress"><dt class="text-tx3">{{ copy.subtasks }}</dt><dd>{{ copy.progress(issue.subtaskProgress.resolved, issue.subtaskProgress.total) }}</dd></div>
          <div v-if="issue.estimateMinutes !== null"><dt class="text-tx3">{{ copy.estimate }}</dt><dd>{{ copy.minutes(issue.estimateMinutes) }}</dd></div>
          <div v-if="issue.spentMinutes !== null"><dt class="text-tx3">{{ copy.spent }}</dt><dd>{{ copy.minutes(issue.spentMinutes) }}</dd></div>
          <div v-if="issue.commentCount !== null"><dt class="text-tx3">{{ copy.comments }}</dt><dd>{{ issue.commentCount }}</dd></div>
          <div v-if="issue.latestComment"><dt class="text-tx3">{{ copy.latestComment }}</dt><dd><template v-if="issue.latestComment.author">{{ issue.latestComment.author.name ?? issue.latestComment.author.login }} · </template>{{ age(issue.latestComment.createdAtMillis) }}</dd></div>
        </dl>
        <div v-if="issue.details?.customFields?.length"><p class="text-gc-10 text-tx3">{{ REPOSITORY_ISSUES_COPY.customFields }}</p><dl><div v-for="field in issue.details?.customFields ?? []" :key="field.name"><dt>{{ field.name }}</dt><dd>{{ field.values.join(', ') }}</dd></div></dl></div>
        <div v-if="issue.details?.comments"><p class="text-gc-10 text-tx3">{{ copy.comments }}</p><p v-if="(issue.details?.comments?.length ?? 0) === 0">{{ REPOSITORY_ISSUES_COPY.emptyComments }}</p><ul v-else><li v-for="(comment, index) in issue.details?.comments ?? []" :key="index"><strong>{{ comment.author ?? REPOSITORY_ISSUES_COPY.unknownAuthor }}</strong> · {{ age(comment.createdAtMillis) }}<div v-html="renderSafeMarkdown(comment.body)" /></li></ul></div>
        <div v-if="issue.details?.linkedPullRequests?.length"><p class="text-gc-10 text-tx3">{{ copy.linkedPullRequests }}</p><ul><li v-for="link in issue.details?.linkedPullRequests ?? []" :key="link.id">{{ sourceName(link.source) }} · {{ link.title }}</li></ul></div>
        <button type="button" data-ui="issue-hover.open" class="rounded-gc-4 border border-bd px-gc-10 py-gc-6 text-ac2 hover:bg-elev" @click="emit('open', issueReference)"><span class="inline-flex items-center gap-gc-4">{{ copy.open }}<GcIcon name="externalLink" aria-hidden="true" size="utility" /></span></button>
      </div>
      <div v-else-if="providerIssue && !loading" class="space-y-gc-12 p-gc-14">
        <h3 class="text-gc-14 font-semibold">{{ providerIssue.title }}</h3>
        <p>{{ providerIssue.source === ISSUE_RELATION_SOURCE_IDS.github ? REPOSITORY_ISSUES_COPY.github : REPOSITORY_ISSUES_COPY.gitlab }} · {{ providerIssue.state }}</p>
        <p>{{ providerIssue.assignees.join(', ') }}</p>
        <p>{{ providerIssue.labels.join(', ') }}</p>
        <div><p class="text-gc-10 text-tx3">{{ copy.description }}</p><div v-if="providerIssue.details?.description" v-html="renderSafeMarkdown(providerIssue.details?.description ?? '')" /><p v-else>{{ REPOSITORY_ISSUES_COPY.noDescription }}</p></div>
        <div><p class="text-gc-10 text-tx3">{{ copy.comments }}</p><ul v-if="providerIssue.details?.comments?.length"><li v-for="(comment, index) in providerIssue.details?.comments ?? []" :key="index"><strong>{{ comment.author ?? REPOSITORY_ISSUES_COPY.unknownAuthor }}</strong> · {{ age(comment.createdAtMillis) }}<div v-html="renderSafeMarkdown(comment.body)" /></li></ul><p v-else>{{ providerIssue.details?.comments ? REPOSITORY_ISSUES_COPY.emptyComments : REPOSITORY_ISSUES_COPY.noComments }}</p></div>
        <div v-if="providerIssue.details?.customFields?.length"><p class="text-gc-10 text-tx3">{{ REPOSITORY_ISSUES_COPY.customFields }}</p><dl><div v-for="field in providerIssue.details?.customFields ?? []" :key="field.name"><dt>{{ field.name }}</dt><dd>{{ field.values.join(', ') }}</dd></div></dl></div>
        <div v-if="providerIssue.details?.linkedIssues?.length"><p class="text-gc-10 text-tx3">{{ copy.linkedIssues }}</p><ul><li v-for="link in providerIssue.details?.linkedIssues ?? []" :key="link.id">{{ sourceName(link.source) }} · {{ link.title }}</li></ul></div>
        <div v-if="providerIssue.details?.linkedPullRequests?.length"><p class="text-gc-10 text-tx3">{{ copy.linkedPullRequests }}</p><ul><li v-for="link in providerIssue.details?.linkedPullRequests ?? []" :key="link.id">{{ sourceName(link.source) }} · {{ link.title }}</li></ul></div>
        <button type="button" data-ui="issue-hover.open" @click="emit('open', target.reference)">{{ copy.open }}</button>
      </div>
      <div v-else-if="outcome?.kind === 'providerLink' && !loading" class="p-gc-14">
        <button type="button" data-ui="issue-hover.open" @click="emit('open', target.reference)">{{ copy.open }}</button>
      </div>
      <div v-else-if="outcome?.kind === 'sourcePicker' && !loading" class="space-y-gc-8 p-gc-14">
        <p>{{ copy.chooseSource }}</p>
        <button v-for="source in outcome.sources" :key="source.issue.connectionId" type="button" data-ui="issue-hover.open"
          class="block rounded-gc-4 border border-bd px-gc-10 py-gc-6 text-ac2 hover:bg-elev"
          @click="emit('open', { connectionId: source.issue.connectionId, issueId: source.issue.issueId })">{{ source.label }} · {{ source.issue.summary }}</button>
      </div>
      <div v-else class="p-gc-14 text-tx2"><p v-if="!loading" role="status">{{ status }}</p><div v-if="loading" class="issue-skeleton" aria-hidden="true"><span /><span /><span /></div></div>
    </section>
  </Teleport>
</template>

<style scoped>
.issue-skeleton { display: grid; gap: 10px; margin-top: 12px; }
.issue-skeleton span { height: 12px; border-radius: 4px; background: var(--gc-elev); }
.issue-skeleton span:last-child { width: 60%; }
</style>
