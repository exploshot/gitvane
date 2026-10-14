<script setup lang="ts">
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { computed, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import type { BranchRef, CommitNode, Signature } from '@/types/generated/bindings'
import { useHovercardPlacement } from '@/composables/useHovercardPlacement'
import { relativeLong } from '@/composables/useRelativeTime'
import { signatureInitials, signatureLabel } from '@/composables/useSignature'
import { refLabel, refTone } from '@/composables/useRefTone'
import { COMMIT_HOVER, COMMIT_HOVER_COPY as copy, commitHovercardId } from '@/constants/commitHover'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { UI_LOCALE } from '@/constants/locale'


const props = defineProps<{ commit: CommitNode; refs: readonly BranchRef[]; now: number; anchor: HTMLElement; issueId: string | null; focusOnOpen: boolean; pinned: boolean }>()
const emit = defineEmits<{ dismiss: []; enter: []; leave: [event: MouseEvent | FocusEvent]; openIssue: [] }>()
const { panel, left, top, width, maximumHeight, ready, update } = useHovercardPlacement(() => props.anchor, () => emit('dismiss'))
const body = computed(() => props.commit.body ?? '')
const copyStatus = ref('')
watch(() => props.commit.sha, () => { copyStatus.value = '' })
async function copyText(value: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(value)
    copyStatus.value = copy.copied
  } catch {
    copyStatus.value = copy.copyFailed
  }
}
function absoluteDate(signature: Signature): string {
  const milliseconds = signature.timestamp * MILLISECONDS_PER_SECOND
  if (!Number.isSafeInteger(milliseconds)) return copy.invalidDate
  const date = new Date(milliseconds)
  if (!Number.isFinite(date.getTime())) return copy.invalidDate
  return new Intl.DateTimeFormat(UI_LOCALE, { dateStyle: 'medium', timeStyle: 'short' }).format(date)
}
watch([ready, () => props.focusOnOpen], ([visible, focus]) => { if (visible && focus) panel.value?.focus() })
watch(() => [props.anchor, props.commit, props.refs, props.issueId], () => { void update() }, { flush: 'post' })
</script>

<template>
  <GcPopover :label="copy.label" :aria-label="copy.label" :anchor="anchor" :focus-on-open="focusOnOpen" @element="panel = $event" @close="emit('dismiss')"
      :id="commitHovercardId(commit.sha)" data-commit-hovercard
      class="text-gc-12 text-tx focus-visible:outline focus-visible:outline-ac"
      :style="{ position: 'fixed', zIndex: ISSUE_HOVER.layer, left: `${left}px`, top: `${top}px`, width: `${width}px`, maxHeight: `${maximumHeight}px`, overflow: 'auto', overflowWrap: 'anywhere', visibility: ready ? 'visible' : 'hidden' }"
      @mouseenter="emit('enter')" @focusin="emit('enter')" @mouseleave="emit('leave', $event)" @focusout="emit('leave', $event)">
      <header class="border-b border-bd px-gc-14 py-gc-10">
        <div class="flex items-start gap-gc-8"><h3 class="min-w-0 flex-1 text-gc-14 font-semibold leading-relaxed">{{ commit.summary }}</h3><span v-if="pinned" data-hovercard-pin role="img" :aria-label="copy.pinned" class="shrink-0 text-ac2"><GcIcon name="pin" size="utility" /></span></div>
        <span v-if="issueId" class="mt-gc-6 inline-flex items-center gap-gc-4"><GcButton unstyled type="button" data-commit-issue class="inline-flex hover:outline hover:outline-ac focus-visible:outline focus-visible:outline-ac" :aria-label="`${copy.linkedIssue}: ${issueId}`" @click="emit('openIssue')"><GcStatusPill tone="accent" :label="issueId" /></GcButton><GcButton size="iconSmall" variant="mutedIcon" type="button" :aria-label="`${copy.copyIssue}: ${issueId}`" @click="copyText(issueId)"><GcIcon name="copy" size="branch" /></GcButton></span>
      </header>
      <div class="space-y-gc-12 p-gc-14">
        <p v-if="body.trim()" data-commit-body class="overflow-y-auto overscroll-contain whitespace-pre-wrap text-gc-11 leading-relaxed text-tx2" :style="{ maxHeight: `${COMMIT_HOVER.bodyMaxHeightPx}px` }">{{ body }}</p>
        <dl class="grid grid-cols-2 gap-gc-8 text-gc-11">
          <div class="space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.author }}</dt><dd class="flex items-center gap-gc-6"><span class="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-acbg text-gc-10 text-ac2" aria-hidden="true">{{ signatureInitials(commit.author) }}</span><span class="min-w-0"><span class="block">{{ signatureLabel(commit.author) }}</span><span class="block break-all text-tx3">{{ commit.author.email }}</span></span></dd></div>
          <div class="space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.committer }}</dt><dd>{{ signatureLabel(commit.committer) }}<span class="block break-all text-tx3">{{ commit.committer.email }}</span></dd></div>
          <div class="col-span-2 space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.date }}</dt><dd>{{ absoluteDate(commit.author) }} · {{ relativeLong(commit.author.timestamp, now) }}</dd></div>
          <div class="col-span-2 space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.commit }}</dt><dd class="font-mono break-all"><GcOidToken :oid="commit.sha" mode="full" /> <GcOidToken :oid="commit.sha" @copy-error="copyStatus = copy.copyFailed" /></dd></div>
          <div class="col-span-2 space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.parents }}</dt><dd v-if="commit.parents.length === 0" class="text-tx2">{{ copy.rootCommit }}</dd><dd v-else class="space-y-gc-2 font-mono break-all"><div v-for="parent in commit.parents" :key="parent"><GcOidToken :oid="parent" mode="full" /> <GcOidToken :oid="parent" @copy-error="copyStatus = copy.copyFailed" /></div></dd></div>
          <div v-if="refs.length" class="col-span-2 space-y-gc-4"><dt class="text-gc-10 text-tx3">{{ copy.refs }}</dt><dd class="flex flex-wrap gap-gc-5"><GcButton v-for="branch in refs" :key="branch.fullName" unstyled type="button" :aria-label="`${copy.copyRef}: ${branch.fullName}`" class="rounded-gc-5 focus-visible:outline focus-visible:outline-ac" @click="copyText(branch.fullName)"><GcRefChip :label="refLabel(branch)" :tone="refTone(branch)" /></GcButton></dd></div>
        </dl>
        <span v-if="copyStatus" role="status" class="text-gc-10 text-tx2">{{ copyStatus }}</span>
      </div>
  </GcPopover>
</template>
