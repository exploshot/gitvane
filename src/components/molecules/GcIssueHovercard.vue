<script setup lang="ts">
import GcIssueTrackerAvatar from '@/components/atoms/GcIssueTrackerAvatar.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIssueFields from '@/components/molecules/GcIssueFields.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { renderSafeMarkdown } from '@/composables/useSafeMarkdown'
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import type { IssueSource } from '@/types/generated/bindings'
import type { IssueHoverTarget } from '@/composables/useIssueHovercard'
import type { IssueHoverOutcome } from '@/composables/useIssueHovercard'
import { ISSUE_HOVER, ISSUE_HOVER_COPY as copy } from '@/constants/issueHover'
import { relativeLong } from '@/composables/useRelativeTime'
import { ISSUE_RELATION_SOURCE_IDS, REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'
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
function age(value: number): string {
  return relativeLong(Math.floor(value / MILLISECONDS_PER_SECOND), Date.now())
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
  <GcPopover :label="copy.label" :aria-label="copy.label" :anchor="target.anchor" @element="panel = $event" @close="emit('close')"
      :id="id" :aria-busy="loading" data-issue-hovercard
      class="rounded-gc-8 border border-bd bg-panel text-gc-12 text-tx shadow-2xl focus-visible:outline focus-visible:outline-ac"
      :style="{ position: 'fixed', zIndex: ISSUE_HOVER.layer, left: `${left}px`, top: `${top}px`, width: `${width}px`, maxHeight: `${maximumHeight}px`, overflow: 'auto', overflowWrap: 'anywhere', visibility: ready ? 'visible' : 'hidden' }"
      @mouseenter="emit('enter')" @focusin="emit('enter')" @mouseleave="emit('leave', $event)" @focusout="emit('leave', $event)">
      <header class="flex items-center gap-gc-8 border-b border-bd px-gc-14 py-gc-10">
        <span class="flex h-8 w-8 shrink-0 items-center justify-center rounded-gc-6 bg-acbg font-semibold text-ac2" aria-hidden="true"><GcIssueTrackerAvatar :reference="issueReference" :asset="issue?.project.icon ?? null" :label="issue?.project.key ?? target.reference.issueId" /></span>
        <div class="min-w-0 flex-1"><strong class="text-ac2">{{ target.reference.issueId }}</strong><p v-if="issue" class="truncate text-gc-11 text-tx3">{{ issue.project.name }}</p></div>
        <GcButton size="content" variant="ghost" type="button" :aria-label="copy.close" class="rounded-gc-3 px-gc-6 py-gc-4 text-tx3 hover:bg-elev" @click="emit('close')"><GcIcon name="x" aria-hidden="true" /></GcButton>
      </header>
      <div v-if="issue && !loading" class="space-y-gc-12 p-gc-14">
        <h3 class="text-gc-14 font-semibold leading-relaxed">{{ issue.summary }}</h3>
        <div v-if="issue.details?.description ?? issue.descriptionExcerpt" class="space-y-gc-4"><p class="text-gc-10 text-tx3">{{ copy.description }}</p><div data-issue-description class="text-gc-11 text-tx2" v-html="renderSafeMarkdown(issue.details?.description ?? issue.descriptionExcerpt ?? '')" /></div>
        <GcIssueFields :issue="issue" />
        <div v-if="issue.details?.customFields?.length"><p class="text-gc-10 text-tx3">{{ REPOSITORY_ISSUES_COPY.customFields }}</p><dl><div v-for="field in issue.details?.customFields ?? []" :key="field.name"><dt>{{ field.name }}</dt><dd>{{ field.values.join(', ') }}</dd></div></dl></div>
        <div v-if="issue.details?.comments"><p class="text-gc-10 text-tx3">{{ copy.comments }}</p><p v-if="(issue.details?.comments?.length ?? 0) === 0">{{ REPOSITORY_ISSUES_COPY.emptyComments }}</p><ul v-else><li v-for="(comment, index) in issue.details?.comments ?? []" :key="index"><strong>{{ comment.author ?? REPOSITORY_ISSUES_COPY.unknownAuthor }}</strong> · {{ age(comment.createdAtMillis) }}<div v-html="renderSafeMarkdown(comment.body)" /></li></ul></div>
        <div v-if="issue.details?.linkedPullRequests?.length"><p class="text-gc-10 text-tx3">{{ copy.linkedPullRequests }}</p><ul><li v-for="link in issue.details?.linkedPullRequests ?? []" :key="link.id">{{ sourceName(link.source) }} · {{ link.title }}</li></ul></div>
        <GcButton size="content" variant="ghost" type="button" data-ui="issue-hover.open" class="rounded-gc-4 border border-bd px-gc-10 py-gc-6 text-ac2 hover:bg-elev" @click="emit('open', issueReference)"><span class="inline-flex items-center gap-gc-4">{{ copy.open }}<GcIcon name="externalLink" aria-hidden="true" size="utility" /></span></GcButton>
      </div>
      <div v-else-if="providerIssue && !loading" class="space-y-gc-12 p-gc-14">
        <h3 class="text-gc-14 font-semibold">{{ providerIssue.title }}</h3>
        <p>{{ providerIssue.source === ISSUE_RELATION_SOURCE_IDS.github ? REPOSITORY_ISSUES_COPY.github : REPOSITORY_ISSUES_COPY.gitlab }}</p>
        <GcIssueFields :issue="providerIssue" />
        <div><p class="text-gc-10 text-tx3">{{ copy.description }}</p><div v-if="providerIssue.details?.description ?? providerIssue.description" v-html="renderSafeMarkdown(providerIssue.details?.description ?? providerIssue.description ?? '')" /><p v-else>{{ REPOSITORY_ISSUES_COPY.noDescription }}</p></div>
        <div><p class="text-gc-10 text-tx3">{{ copy.comments }}</p><ul v-if="providerIssue.details?.comments?.length"><li v-for="(comment, index) in providerIssue.details?.comments ?? []" :key="index"><strong>{{ comment.author ?? REPOSITORY_ISSUES_COPY.unknownAuthor }}</strong> · {{ age(comment.createdAtMillis) }}<div v-html="renderSafeMarkdown(comment.body)" /></li></ul><p v-else-if="providerIssue.details?.comments">{{ REPOSITORY_ISSUES_COPY.emptyComments }}</p></div>
        <div v-if="providerIssue.details?.customFields?.length"><p class="text-gc-10 text-tx3">{{ REPOSITORY_ISSUES_COPY.customFields }}</p><dl><div v-for="field in providerIssue.details?.customFields ?? []" :key="field.name"><dt>{{ field.name }}</dt><dd>{{ field.values.join(', ') }}</dd></div></dl></div>
        <div v-if="providerIssue.details?.linkedIssues?.length"><p class="text-gc-10 text-tx3">{{ copy.linkedIssues }}</p><ul><li v-for="link in providerIssue.details?.linkedIssues ?? []" :key="link.id">{{ sourceName(link.source) }} · {{ link.title }}</li></ul></div>
        <div v-if="providerIssue.details?.linkedPullRequests?.length"><p class="text-gc-10 text-tx3">{{ copy.linkedPullRequests }}</p><ul><li v-for="link in providerIssue.details?.linkedPullRequests ?? []" :key="link.id">{{ sourceName(link.source) }} · {{ link.title }}</li></ul></div>
        <GcButton size="content" variant="ghost" type="button" data-ui="issue-hover.open" @click="emit('open', target.reference)">{{ copy.open }}</GcButton>
      </div>
      <div v-else-if="outcome?.kind === 'providerLink' && !loading" class="p-gc-14">
        <GcButton size="content" variant="ghost" type="button" data-ui="issue-hover.open" @click="emit('open', target.reference)">{{ copy.open }}</GcButton>
      </div>
      <div v-else-if="outcome?.kind === 'sourcePicker' && !loading" class="space-y-gc-8 p-gc-14">
        <p>{{ copy.chooseSource }}</p>
        <GcButton size="content" variant="ghost" v-for="source in outcome.sources" :key="source.issue.connectionId" type="button" data-ui="issue-hover.open"
          class="block rounded-gc-4 border border-bd px-gc-10 py-gc-6 text-ac2 hover:bg-elev"
          @click="emit('open', { connectionId: source.issue.connectionId, issueId: source.issue.issueId })">{{ source.label }} · {{ source.issue.summary }}</GcButton>
      </div>
      <div v-else class="p-gc-14 text-tx2"><div v-if="loading" class="issue-skeleton" aria-hidden="true"><span /><span /><span /></div></div>
  </GcPopover>
</template>

<style scoped>
.issue-skeleton { display: grid; gap: 10px; margin-top: 12px; }
.issue-skeleton span { height: 12px; border-radius: 4px; background: var(--gc-elev); }
.issue-skeleton span:last-child { width: 60%; }
</style>
