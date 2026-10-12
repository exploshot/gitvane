<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { computed } from 'vue'
import { STACK_OUTCOME_COLORS, STACK_OUTCOME_LABELS, STACK_OUTCOME_TONES, STACK_VERDICT_COLORS, STACK_ROW_COPY, STACK_VERDICT_EXPLAINERS } from '@/constants/stackView'

import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import {
  STACK_ANCHOR_VERDICT_EXPLAINERS,
  STACK_ANCHOR_VERDICT_LABELS,
  STACK_ANCHOR_VERDICT_TONES,
  STACK_COPY,
  STACK_NODE_INDENT_PX,
  STACK_JOIN_GATE_LABELS,
  STACK_JOIN_GATE_TONES,
  STACK_NODE_VERDICT_LABELS,
  STACK_NODE_VERDICT_TONES,
  STACK_RESOLUTION_PROVENANCE_EXPLAINERS,
  STACK_RESOLUTION_PROVENANCE_LABELS,
  STACK_RESOLUTION_PROVENANCE_TONES,
  STACK_RESOLUTION_TIER_EXPLAINERS,
  STACK_RESOLUTION_TIER_LABELS,
  STACK_RESOLUTION_TIER_TONES,
} from '@/constants/stacks'
import type { StackJoinGate } from '@/constants/stacks'
import type {
  StackNodeOutcome,
  StackMergeBaseCollapse,
  StackNavigationJoin,
  StackNodePreviewVerdict,
  StackResolutionDetail,
  StackResolutionTier,
} from '@/types/generated/bindings'

const props = defineProps<{
  stateLabel?: string
  compact?: boolean
  lane?: boolean
  outcome?: StackNodeOutcome['kind'] | null
  branchName: string
  verdict: StackNodePreviewVerdict | null
  skipped?: boolean
  depth?: number
  parentBranches?: string
  historical?: boolean
  paused?: boolean
  frozen?: boolean
  trailingOid?: string
  mergeBaseCollapse?: StackMergeBaseCollapse | null
  resolutionTier?: StackResolutionTier | null
  resolutionDetail?: StackResolutionDetail | null
  join?: StackNavigationJoin | null
}>()

// see NGG-453: gateOpen arrives derived from git-engine; the row only maps it.
const joinGate = computed<StackJoinGate | null>(() => {
  const join = props.join
  if (join === null || join === undefined) return null
  return join.gateOpen ? 'open' : 'blocked'
})

const joinExplanation = computed(() => {
  const join = props.join
  if (join === null || join === undefined) return null
  const parents = join.secondaryParents.map((link) => link.branchName).join(STACK_COPY.joinGateSeparator)
  return join.gateOpen
    ? STACK_COPY.joinGateOpenExplainer(parents, join.secondaryParents.length)
    : STACK_COPY.joinGateBlockedExplainer(parents, join.secondaryParents.length)
})

// see NGG-427: the badge names the anchor's own verdict, so a declined anchor
// does not read as the recovered-anchor case.
const collapseVerdict = computed(() => props.mergeBaseCollapse?.anchorVerdict ?? null)

const collapseExplanation = computed(() => {
  const collapse = props.mergeBaseCollapse
  if (collapse === null || collapse === undefined) return null
  return STACK_ANCHOR_VERDICT_EXPLAINERS[collapse.anchorVerdict](collapse)
})

// see NGG-548/550: provenance is only defined for structural resolution.
const resolutionProvenance = computed(() => props.resolutionTier === 'structural'
  ? props.resolutionDetail?.provenance ?? null
  : null)
</script>

<template>
  <component :is="compact ? 'div' : 'li'"
    :data-stack-node="branchName"
    :data-stack-depth="depth"
    :style="compact || depth === undefined ? undefined : { marginInlineStart: `${depth * STACK_NODE_INDENT_PX}px` }"
    :data-stack-paused="String(paused === true)"
    class="flex items-center gap-gc-8 rounded-gc-6 px-gc-8 py-gc-6"
    :class="paused === true ? 'border border-amber bg-running' : 'border border-transparent'"
  >
    <span :class="compact ? 'sr-only' : 'min-w-0 flex-1 truncate font-mono text-gc-12_5 text-tx'">
      {{ branchName }}
      <span v-if="parentBranches !== undefined" data-stack-parent class="block text-gc-11_5 text-tx3">{{ STACK_COPY.parentBranches(parentBranches) }}</span>
    </span>
    <GcStatusPill v-if="frozen === true" :data-stack-frozen="branchName" tone="neutral" :label="STACK_COPY.frozenBranch" :title="STACK_ROW_COPY.frozenExplainer" />
    <span v-if="trailingOid !== undefined" :data-stack-after="branchName" class="shrink-0 font-mono text-gc-12 text-tx3"><GcOidToken :oid="trailingOid" mode="full" /></span>
    <GcStatusPill
      v-if="collapseExplanation !== null && collapseVerdict !== null"
      :data-stack-merge-base-collapse="branchName" :data-stack-anchor-verdict="collapseVerdict"
      :tone="STACK_ANCHOR_VERDICT_TONES[collapseVerdict]"
      :label="STACK_ANCHOR_VERDICT_LABELS[collapseVerdict]" :title="collapseExplanation"
    />
    <GcStatusPill
      v-if="resolutionTier !== null && resolutionTier !== undefined"
      :data-stack-resolution-tier="branchName" :tone="STACK_RESOLUTION_TIER_TONES[resolutionTier]"
      :label="STACK_RESOLUTION_TIER_LABELS[resolutionTier]"
      :title="STACK_RESOLUTION_TIER_EXPLAINERS[resolutionTier]"
    />
    <GcStatusPill
      v-if="resolutionProvenance !== null"
      :data-stack-resolution-provenance="branchName" :data-stack-resolution-provenance-kind="resolutionProvenance"
      :tone="STACK_RESOLUTION_PROVENANCE_TONES[resolutionProvenance]"
      :label="STACK_RESOLUTION_PROVENANCE_LABELS[resolutionProvenance]"
      :title="STACK_RESOLUTION_PROVENANCE_EXPLAINERS[resolutionProvenance]"
    />
    <GcStatusPill
      v-if="joinGate !== null && joinExplanation !== null"
      :data-stack-join-gate="joinGate" :data-stack-join-branch="branchName"
      :tone="STACK_JOIN_GATE_TONES[joinGate]" :label="STACK_JOIN_GATE_LABELS[joinGate]"
      :title="joinExplanation"
    />
    <GcStatusPill v-if="!historical && skipped" :data-stack-skipped="branchName" tone="warning" :label="STACK_COPY.skippedBranch" :title="STACK_ROW_COPY.skippedExplainer" />
    <GcStatusPill v-else-if="!historical && stateLabel !== undefined" data-stack-current-state tone="neutral" :label="stateLabel" :title="STACK_ROW_COPY.layerExplainer" />
    <GcStatusPill v-else-if="!historical && verdict === null && outcome" data-stack-current-state :data-stack-outcome="outcome" :class="{ 'stack-node-lane-outcome': lane }" :style="{ color: STACK_OUTCOME_COLORS[outcome] }" :tone="STACK_OUTCOME_TONES[outcome]" :label="STACK_OUTCOME_LABELS[outcome]" :title="STACK_ROW_COPY[outcome]" />
    <GcStatusPill v-else-if="!historical" :style="verdict === null ? undefined : { color: STACK_VERDICT_COLORS[verdict] }" data-stack-current-state :tone="verdict === null ? 'neutral' : STACK_NODE_VERDICT_TONES[verdict]" :label="verdict === null ? STACK_COPY.nodeNotChecked : STACK_NODE_VERDICT_LABELS[verdict]" :title="verdict === null ? STACK_COPY.nodeNotChecked : STACK_VERDICT_EXPLAINERS[verdict]" />
  </component>
</template>

<style scoped>
.stack-node-lane-outcome { border: 0; padding: var(--gc-size-3) var(--gc-size-8); font-size: var(--gc-size-10_5); white-space: nowrap; }
.stack-node-lane-outcome[data-stack-outcome='inSync'] { background: var(--gc-passed); }
.stack-node-lane-outcome[data-stack-outcome='parentMoved'], .stack-node-lane-outcome[data-stack-outcome='parentMovedAndTipMovedExternally'] { background: var(--gc-running); }
.stack-node-lane-outcome[data-stack-outcome='tipMovedExternally'] { background: var(--gc-ref-blue); }
</style>
