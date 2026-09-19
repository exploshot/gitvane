<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { STACK_COPY } from '@/constants/stacks'
import { stackRefusalMessage, upstreamMergeReparentOffered, useStacksStore } from '@/stores/stacks'

const props = defineProps<{ repoPath: string | null }>()
const emit = defineEmits<{ continueScan: [] }>()

const stacks = useStacksStore()
const state = computed(() => props.repoPath === null ? null : stacks.stateFor(props.repoPath))
const banner = computed(() => state.value?.upstreamMergeBanner ?? null)
const heading = computed(() => banner.value?.detection.kind === 'partiallyMerged'
  ? STACK_COPY.upstreamMergePartialHeading
  : STACK_COPY.upstreamMergeBannerHeading)
const body = computed(() => {
  const activeBanner = banner.value
  if (activeBanner === null) return ''
  const { parentBranch, childBranch } = activeBanner.edge
  if (activeBanner.detection.kind === 'partiallyMerged') {
    return STACK_COPY.upstreamMergePartialBody(
      parentBranch, activeBanner.newBaseBranch, childBranch, activeBanner.detection.unmatchedBranchCommits.length,
    )
  }
  return STACK_COPY.upstreamMergeBannerBody(parentBranch, activeBanner.newBaseBranch, childBranch)
})

const reparentOffered = computed(() => upstreamMergeReparentOffered(banner.value))
const reparentBusy = computed(() => state.value?.upstreamMergeReparentBusy === true)
const reparentLabel = computed(() => banner.value === null
  ? ''
  : STACK_COPY.upstreamMergeReparentAction(banner.value.edge.childBranch, banner.value.newBaseBranch))
const reparentError = computed(() => {
  const error = state.value?.upstreamMergeReparentError ?? null
  return error === null ? null : stackRefusalMessage(error)
})
const reparentedNotice = computed(() => {
  const edge = state.value?.upstreamMergeReparentedEdge ?? null
  return edge === null ? null : STACK_COPY.upstreamMergeReparented(edge.childBranch, edge.parentBranch)
})

async function reparent(): Promise<void> {
  const repoPath = props.repoPath
  if (repoPath === null) return
  if (await stacks.reparentOntoMergedUpstream(repoPath)) emit('continueScan')
}

async function review(): Promise<void> {
  const repoPath = props.repoPath
  const activeBanner = banner.value
  if (repoPath === null || activeBanner === null) return
  await stacks.openUpstreamMergePreview(repoPath, activeBanner.stackId)
}

function dismiss(): void {
  if (props.repoPath === null) return
  stacks.dismissUpstreamMergeBanner(props.repoPath)
  emit('continueScan')
}
</script>

<template>
  <div v-if="banner !== null" role="status" data-ui="stacks.upstream-merge-banner" class="flex items-center gap-gc-8 border-b border-amber bg-running px-gc-12 py-gc-8">
    <GcIcon name="warning" size="control" class="text-amber" />
    <div class="min-w-0 flex-1">
      <p :data-stack-upstream-merge-kind="banner.detection.kind" class="text-gc-12_5 text-tx">{{ heading }}</p>
      <p :data-stack-upstream-merge-child="banner.edge.childBranch" class="text-gc-11_5 text-tx2">{{ body }}</p>
    </div>
    <GcButton
      v-if="reparentOffered" data-stack-reparent-upstream-merge variant="primary"
      :disabled="reparentBusy" @click="reparent"
    >{{ reparentBusy ? STACK_COPY.upstreamMergeReparenting : reparentLabel }}</GcButton>
    <GcButton data-stack-review-upstream-merge @click="review">{{ STACK_COPY.upstreamMergeBannerAction }}</GcButton>
    <GcButton data-stack-dismiss-upstream-merge @click="dismiss">{{ STACK_COPY.upstreamMergeBannerDismiss }}</GcButton>
  </div>
  <p
    v-if="reparentError !== null" role="alert" data-stack-reparent-upstream-merge-error
    class="border-b border-bd px-gc-12 py-gc-8 text-gc-12 text-red"
  >{{ STACK_COPY.upstreamMergeReparentFailed }} {{ reparentError }}</p>
  <p
    v-if="reparentedNotice !== null" role="status" data-stack-reparent-upstream-merge-done
    class="border-b border-bd px-gc-12 py-gc-8 text-gc-12 text-tx2"
  >{{ reparentedNotice }}</p>
  <div v-if="state?.upstreamMergeError" role="alert" class="flex items-center gap-gc-8 border-b border-bd px-gc-12 py-gc-8">
    <p data-stack-upstream-merge-error class="min-w-0 flex-1 text-gc-12 text-tx3">{{ STACK_COPY.upstreamMergeCheckFailed }}</p>
    <GcButton data-stack-retry-upstream-merge @click="emit('continueScan')">{{ STACK_COPY.upstreamMergeCheckRetry }}</GcButton>
  </div>
  <div v-if="state?.upstreamMergeScanIncomplete" role="status" class="flex items-center gap-gc-8 border-b border-bd px-gc-12 py-gc-8">
    <p data-stack-upstream-merge-incomplete class="min-w-0 flex-1 text-gc-12 text-tx3">{{ STACK_COPY.upstreamMergeScanIncomplete }}</p>
    <GcButton data-stack-continue-upstream-merge-scan @click="emit('continueScan')">{{ STACK_COPY.upstreamMergeScanContinue }}</GcButton>
  </div>
</template>
