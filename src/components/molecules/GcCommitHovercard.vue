<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import type { BranchRef, CommitNode, Signature } from '@/types/generated/bindings'
import { hovercardPosition } from '@/composables/hovercardPosition'
import { relativeLong } from '@/composables/useRelativeTime'
import { signatureInitials, signatureLabel } from '@/composables/useSignature'
import { refLabel, refTone } from '@/composables/useRefTone'
import { COMMIT_GRAPH_SHORT_SHA_LENGTH } from '@/constants/graph'
import { COMMIT_HOVER, COMMIT_HOVER_COPY as copy, commitHovercardId } from '@/constants/commitHover'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { UI_LOCALE } from '@/constants/locale'
import { MILLISECONDS_PER_SECOND } from '@/constants/repositoryView'

const props = defineProps<{ commit: CommitNode; refs: readonly BranchRef[]; now: number; anchor: HTMLElement; issueId: string | null; focusOnOpen: boolean }>()
const emit = defineEmits<{ dismiss: []; enter: []; leave: [event: MouseEvent | FocusEvent]; openIssue: [] }>()
const panel = ref<HTMLElement | null>(null)
const left = ref(ISSUE_HOVER.margin as number)
const top = ref(ISSUE_HOVER.margin as number)
const ready = ref(false)
const width = ref(ISSUE_HOVER.width as number)
const maximumHeight = ref(0)
const shortSha = computed(() => props.commit.sha.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH))
const body = computed(() => props.commit.body ?? '')
function absoluteDate(signature: Signature): string {
  const milliseconds = signature.timestamp * MILLISECONDS_PER_SECOND
  if (!Number.isSafeInteger(milliseconds)) return copy.invalidDate
  const date = new Date(milliseconds)
  if (!Number.isFinite(date.getTime())) return copy.invalidDate
  return new Intl.DateTimeFormat(UI_LOCALE, { dateStyle: 'medium', timeStyle: 'short' }).format(date)
}
let positioning = 0
async function position(): Promise<void> {
  const run = ++positioning
  width.value = Math.max(0, Math.min(ISSUE_HOVER.width, window.innerWidth - ISSUE_HOVER.margin * 2))
  maximumHeight.value = Math.max(0, window.innerHeight - ISSUE_HOVER.margin * 2)
  await nextTick()
  if (run !== positioning || panel.value === null) return
  if (!props.anchor.isConnected) { emit('dismiss'); return }
  const coordinates = hovercardPosition(props.anchor.getBoundingClientRect(), panel.value.getBoundingClientRect(), window.innerWidth, window.innerHeight)
  left.value = coordinates.left
  top.value = coordinates.top
  ready.value = true
}
watch([ready, () => props.focusOnOpen], ([visible, focus]) => { if (visible && focus) panel.value?.focus() })
let resize: ResizeObserver | null = null
watch(panel, element => {
  resize?.disconnect()
  if (element !== null) { resize = new ResizeObserver(() => { void position() }); resize.observe(element); void position() }
}, { flush: 'post' })
watch(() => [props.anchor, props.commit, props.refs, props.issueId], () => { void position() }, { flush: 'post' })
window.addEventListener('resize', position)
onBeforeUnmount(() => { positioning += 1; resize?.disconnect(); window.removeEventListener('resize', position) })
</script>

<template>
  <GcPopover :label="copy.label" :aria-label="copy.label" :anchor="anchor" :focus-on-open="focusOnOpen" @element="panel = $event" @close="emit('dismiss')"
      :id="commitHovercardId(commit.sha)" data-commit-hovercard
      class="rounded-gc-8 border border-bd bg-panel text-gc-12 text-tx shadow-2xl focus-visible:outline focus-visible:outline-ac"
      :style="{ position: 'fixed', zIndex: ISSUE_HOVER.layer, left: `${left}px`, top: `${top}px`, width: `${width}px`, maxHeight: `${maximumHeight}px`, overflow: 'auto', overflowWrap: 'anywhere', visibility: ready ? 'visible' : 'hidden' }"
      @mouseenter="emit('enter')" @focusin="emit('enter')" @mouseleave="emit('leave', $event)" @focusout="emit('leave', $event)">
      <header class="border-b border-bd px-gc-14 py-gc-10">
        <h3 class="text-gc-14 font-semibold leading-relaxed">{{ commit.summary }}</h3>
        <GcButton v-if="issueId" size="content" variant="ghost" type="button" data-commit-issue class="mt-gc-6 inline-flex rounded-gc-3 bg-acbg px-gc-6 py-gc-2 text-gc-11 text-ac2 hover:outline hover:outline-ac focus-visible:outline focus-visible:outline-ac" :aria-label="`${copy.linkedIssue}: ${issueId}`" @click="emit('openIssue')">{{ issueId }}</GcButton>
      </header>
      <div class="space-y-gc-12 p-gc-14">
        <p v-if="body.trim()" data-commit-body class="overflow-y-auto whitespace-pre-wrap text-gc-11 leading-relaxed text-tx2" :style="{ maxHeight: `${COMMIT_HOVER.bodyMaxHeightPx}px` }">{{ body }}</p>
        <dl class="grid grid-cols-2 gap-gc-8 text-gc-11">
          <div class="space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.author }}</dt><dd class="flex items-center gap-gc-6"><span class="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-acbg text-gc-10 text-ac2" aria-hidden="true">{{ signatureInitials(commit.author) }}</span><span class="min-w-0"><span class="block">{{ signatureLabel(commit.author) }}</span><span class="block break-all text-tx3">{{ commit.author.email }}</span></span></dd></div>
          <div class="space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.committer }}</dt><dd>{{ signatureLabel(commit.committer) }}<span class="block break-all text-tx3">{{ commit.committer.email }}</span></dd></div>
          <div class="col-span-2 space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.date }}</dt><dd>{{ absoluteDate(commit.author) }} · {{ relativeLong(commit.author.timestamp, now) }}</dd></div>
          <div class="col-span-2 space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.commit }}</dt><dd class="font-mono break-all">{{ commit.sha }} <span class="text-tx3">({{ shortSha }})</span></dd></div>
          <div class="col-span-2 space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.parents }}</dt><dd v-if="commit.parents.length === 0" class="text-tx2">{{ copy.rootCommit }}</dd><dd v-else class="space-y-gc-2 font-mono break-all"><div v-for="parent in commit.parents" :key="parent">{{ parent }}</div></dd></div>
          <div v-if="refs.length" class="col-span-2 space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.refs }}</dt><dd class="flex flex-wrap gap-gc-5"><GcRefChip v-for="branch in refs" :key="branch.fullName" :label="refLabel(branch)" :tone="refTone(branch)" /></dd></div>
        </dl>
      </div>
  </GcPopover>
</template>
