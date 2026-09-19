<script setup lang="ts">
import { computed } from 'vue'

import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import {
  STACK_COPY,
  STACK_NODE_VERDICT_LABELS,
  STACK_NODE_VERDICT_TONES,
  STACK_RESOLUTION_TIER_EXPLAINERS,
  STACK_RESOLUTION_TIER_LABELS,
  STACK_RESOLUTION_TIER_TONES,
} from '@/constants/stacks'
import type {
  StackMergeBaseCollapse,
  StackNodePreviewVerdict,
  StackResolutionTier,
} from '@/types/generated/bindings'

const props = defineProps<{
  branchName: string
  verdict: StackNodePreviewVerdict
  paused?: boolean
  trailingOid?: string
  mergeBaseCollapse?: StackMergeBaseCollapse | null
  resolutionTier?: StackResolutionTier | null
}>()

const collapseExplanation = computed(() => {
  const collapse = props.mergeBaseCollapse
  if (collapse === null || collapse === undefined) return null
  return collapse.recoveredAnchorOid === null
    ? STACK_COPY.mergeBaseCollapseUnresolved(collapse.graphMergeBaseOid)
    : STACK_COPY.mergeBaseCollapseRecovered(collapse.graphMergeBaseOid, collapse.recoveredAnchorOid)
})
</script>

<template>
  <li
    :data-stack-node="branchName"
    :data-stack-paused="String(paused === true)"
    class="flex items-center gap-gc-8 rounded-gc-6 px-gc-8 py-gc-6"
    :class="paused === true ? 'border border-amber bg-running' : 'border border-transparent'"
  >
    <span class="min-w-0 flex-1 truncate font-mono text-gc-12_5 text-tx">{{ branchName }}</span>
    <span v-if="trailingOid !== undefined" :data-stack-after="branchName" class="shrink-0 font-mono text-gc-12 text-tx3">{{ trailingOid }}</span>
    <GcStatusPill
      v-if="collapseExplanation !== null"
      :data-stack-merge-base-collapse="branchName" tone="running"
      :label="STACK_COPY.mergeBaseCollapseBadge" :title="collapseExplanation"
    />
    <GcStatusPill
      v-if="resolutionTier !== null && resolutionTier !== undefined"
      :data-stack-resolution-tier="branchName" :tone="STACK_RESOLUTION_TIER_TONES[resolutionTier]"
      :label="STACK_RESOLUTION_TIER_LABELS[resolutionTier]"
      :title="STACK_RESOLUTION_TIER_EXPLAINERS[resolutionTier]"
    />
    <GcStatusPill :tone="STACK_NODE_VERDICT_TONES[verdict]" :label="STACK_NODE_VERDICT_LABELS[verdict]" />
  </li>
</template>
