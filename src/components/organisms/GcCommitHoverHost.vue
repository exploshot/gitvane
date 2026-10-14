<script setup lang="ts">
import { computed, inject, onBeforeUnmount, ref, watch } from 'vue'
import GcCommitHovercard from '@/components/molecules/GcCommitHovercard.vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { issueReferences } from '@/composables/issueReferences'
import { useHovercardTiming } from '@/composables/useHovercardTiming'
import { COMMIT_HOVER, COMMIT_HOVER_KEYS } from '@/constants/commitHover'
import type { BranchRef, CommitNode } from '@/types/generated/bindings'

const props = defineProps<{
  renderedShas: readonly string[]; refsBySha: ReadonlyMap<string, BranchRef[]>; now: number; identity: string
}>()
const emit = defineEmits<{ active: [sha: string | null] }>()
const issueHover = inject(ISSUE_HOVER_CONTEXT, null)
const card = ref<{ commit: CommitNode; anchor: HTMLElement; focus: boolean } | null>(null)
const timing = useHovercardTiming(COMMIT_HOVER.delayMs, COMMIT_HOVER.closeDelayMs, COMMIT_HOVER.pinAfterMs, dismiss)
let pendingAnchor: HTMLElement | null = null
function dismiss(): void {
  timing.reset()
  pendingAnchor = null
  card.value = null
  emit('active', null)
  document.removeEventListener('keydown', onKeydown)
  document.removeEventListener('scroll', onScroll, true)
}
function onKeydown(event: KeyboardEvent): void {
  if (event.key !== COMMIT_HOVER_KEYS.dismiss) return
  const anchor = card.value?.anchor
  const fromCard = event.target instanceof Element && event.target.closest('[data-commit-hovercard]') !== null
  dismiss()
  if (fromCard && anchor?.isConnected) {
    anchor.focus()
    timing.cancelOpen()
  }
}
function onScroll(event: Event): void {
  if (!(event.target instanceof Element) || event.target.closest('[data-commit-hovercard]') === null) dismiss()
}
function show(commit: CommitNode, anchor: HTMLElement, focus: boolean, pointer: boolean): void {
  if (!anchor.isConnected || !props.renderedShas.includes(commit.sha)
    || anchor.closest('[data-commit-row]')?.getAttribute('data-commit-sha') !== commit.sha) return
  dismiss()
  timing.opened(anchor, pointer)
  card.value = { commit, anchor, focus }
  emit('active', commit.sha)
  document.addEventListener('keydown', onKeydown)
  document.addEventListener('scroll', onScroll, true)
}
function onHover(commit: CommitNode, anchor: HTMLElement | null, pointer: boolean): void {
  if (anchor === null) { pendingAnchor = null; timing.leaveTrigger(); return }
  timing.cancelClose()
  if (card.value?.anchor === anchor) {
    if (pointer) timing.resumePin()
    return
  }
  if (pendingAnchor === anchor && !pointer) return
  if (!timing.pinned.value) dismiss()
  pendingAnchor = anchor
  timing.scheduleOpen(() => { pendingAnchor = null; show(commit, anchor, false, pointer) })
}
function focus(commit: CommitNode, anchor: HTMLElement): void {
  show(commit, anchor, true, false)
}
function scheduleClose(): void {
  if (card.value === null) return
  timing.scheduleClose()
}
function openIssue(): void {
  card.value?.anchor.closest('[data-commit-row]')?.querySelector<HTMLButtonElement>('.issue-pill')?.focus()
}
const issueId = computed(() => card.value === null || issueHover === null ? null
  : issueReferences(card.value.commit.summary, issueHover.bindings.value, issueHover.provider.value)[0]?.issueId ?? null)
watch(() => props.identity, dismiss)
watch(() => props.renderedShas, () => {
  const current = card.value
  if (current !== null && (!current.anchor.isConnected || !props.renderedShas.includes(current.commit.sha)
    || current.anchor.closest('[data-commit-row]')?.getAttribute('data-commit-sha') !== current.commit.sha)) dismiss()
}, { flush: 'post' })
onBeforeUnmount(dismiss)
defineExpose({ onHover, focus, dismiss })
</script>

<template>
  <GcCommitHovercard v-if="card !== null" :commit="card.commit" :refs="refsBySha.get(card.commit.sha) ?? []"
    :now="now" :anchor="card.anchor" :issue-id="issueId" :focus-on-open="card.focus" :pinned="timing.pinned.value"
    @enter="timing.cancelClose" @leave="scheduleClose" @dismiss="dismiss" @open-issue="openIssue" />
</template>
