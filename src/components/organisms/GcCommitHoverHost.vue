<script setup lang="ts">
import { computed, inject, onBeforeUnmount, ref, watch } from 'vue'
import GcCommitHovercard from '@/components/molecules/GcCommitHovercard.vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { issueReferences } from '@/composables/issueReferences'
import { COMMIT_HOVER, COMMIT_HOVER_KEYS } from '@/constants/commitHover'
import type { BranchRef, CommitNode } from '@/types/generated/bindings'

const props = defineProps<{
  renderedShas: readonly string[]; refsBySha: ReadonlyMap<string, BranchRef[]>; now: number; identity: string
}>()
const emit = defineEmits<{ active: [sha: string | null] }>()
const issueHover = inject(ISSUE_HOVER_CONTEXT, null)
const card = ref<{ commit: CommitNode; anchor: HTMLElement; focus: boolean } | null>(null)
let openTimer: ReturnType<typeof setTimeout> | null = null
let closeTimer: ReturnType<typeof setTimeout> | null = null
function cancelOpen(): void {
  if (openTimer !== null) clearTimeout(openTimer)
  openTimer = null
}
function cancelClose(): void {
  if (closeTimer !== null) clearTimeout(closeTimer)
  closeTimer = null
}
function dismiss(): void {
  cancelOpen()
  cancelClose()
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
    cancelOpen()
  }
}
function onScroll(event: Event): void {
  if (!(event.target instanceof Element) || event.target.closest('[data-commit-hovercard]') === null) dismiss()
}
function show(commit: CommitNode, anchor: HTMLElement, focus: boolean): void {
  if (!anchor.isConnected || !props.renderedShas.includes(commit.sha)
    || anchor.closest('[data-commit-row]')?.getAttribute('data-commit-sha') !== commit.sha) return
  issueHover?.dismiss()
  card.value = { commit, anchor, focus }
  emit('active', commit.sha)
  document.addEventListener('keydown', onKeydown)
  document.addEventListener('scroll', onScroll, true)
}
function onHover(commit: CommitNode, anchor: HTMLElement | null): void {
  if (anchor === null) { cancelOpen(); scheduleClose(); return }
  cancelClose()
  if (card.value?.anchor === anchor) return
  dismiss()
  issueHover?.dismiss()
  openTimer = setTimeout(() => {
    openTimer = null
    show(commit, anchor, false)
  }, COMMIT_HOVER.delayMs)
}
function focus(commit: CommitNode, anchor: HTMLElement): void {
  dismiss()
  show(commit, anchor, true)
}
function scheduleClose(): void {
  if (card.value === null) return
  cancelClose()
  closeTimer = setTimeout(dismiss, COMMIT_HOVER.closeDelayMs)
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
    :now="now" :anchor="card.anchor" :issue-id="issueId" :focus-on-open="card.focus"
    @enter="cancelClose" @leave="scheduleClose" @dismiss="dismiss" @open-issue="openIssue" />
</template>
