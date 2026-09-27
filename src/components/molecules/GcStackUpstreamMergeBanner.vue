<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { STACK_COPY } from '@/constants/stacks'
import { STACK_MERGE_KIND_LABELS, STACK_MODE_COPY } from '@/constants/stackModes'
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
  <div v-if="banner !== null" role="status" data-ui="stacks.upstream-merge-banner" class="flex flex-wrap items-center gap-gc-8 border-b border-amber bg-running px-gc-12 py-gc-8">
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
    <div v-if="banner.detection.kind !== 'notMerged'" data-stack-merge-details class="w-full overflow-x-auto text-gc-12">
      <p class="text-tx2">{{ STACK_MODE_COPY.mergeKind }} · {{ STACK_MERGE_KIND_LABELS[banner.detection.mergeKind] }}</p>
      <details v-if="banner.detection.matched.length > 0" data-stack-merge-pairings class="mt-gc-6">
        <summary class="cursor-pointer text-tx2">{{ STACK_MODE_COPY.matched }} · {{ banner.detection.matched.length }}</summary>
        <table class="mt-gc-6 w-full table-fixed text-left">
          <thead class="text-tx3"><tr><th class="py-gc-4">{{ STACK_MODE_COPY.branchCommit }}</th><th>{{ STACK_MODE_COPY.upstreamCommit }}</th></tr></thead>
          <tbody><tr v-for="pair in banner.detection.matched" :key="pair.branchCommitOid" class="border-t border-bd font-mono text-tx2">
            <td class="truncate py-gc-4" :title="pair.branchCommitOid">{{ pair.branchCommitOid }}</td>
            <td class="truncate" :title="pair.upstreamCommitOid">{{ pair.upstreamCommitOid }}</td>
          </tr></tbody>
        </table>
      </details>
      <details v-if="banner.detection.kind === 'partiallyMerged' && banner.detection.unmatchedBranchCommits.length > 0" data-stack-merge-unmatched class="mt-gc-6">
        <summary class="cursor-pointer text-amber">{{ STACK_MODE_COPY.unmatched }} · {{ banner.detection.unmatchedBranchCommits.length }}</summary>
        <p v-for="oid in banner.detection.unmatchedBranchCommits" :key="oid" class="truncate font-mono text-tx2">{{ oid }}</p>
      </details>
    </div>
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
