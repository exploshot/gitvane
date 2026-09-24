<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStackNodeRow from '@/components/molecules/GcStackNodeRow.vue'
import GcStackPreviewGraph from '@/components/molecules/GcStackPreviewGraph.vue'
import type { StackNextSteps } from '@/composables/useStackPlan'
import {
  affectedRefForBranch,
  groupStackPreviewByVerdict,
  isProvisionalBranch,
  mergeBaseCollapseForBranch,
  orderStackNodes,
  stackPreviewHasConflicts,
  stackPreviewMovingRefCount,
  verdictForBranch,
} from '@/composables/useStackPlan'
import { STACK_GRAPH_SIDES, stackPreviewHasGraph } from '@/composables/useStackPreviewGraph'
import { STACK_COPY, STACK_NODE_VERDICT_LABELS, STACK_SHORT_OID_LENGTH } from '@/constants/stacks'
import type { Stack, StackMergeBaseCollapse, StackNodePreviewVerdict, StackPreview } from '@/types/generated/bindings'

const props = defineProps<{
  stack: Stack
  preview: StackPreview
  nextSteps: StackNextSteps
  applying: boolean
  blocked: boolean
  branchTips: ReadonlyMap<string, string>
}>()

defineEmits<{ apply: [] }>()

function shortOid(oid: string): string {
  return oid.slice(0, STACK_SHORT_OID_LENGTH)
}

function afterOidLabel(branchName: string, beforeOid: string, proposedOid: string | null): string {
  if (proposedOid === null || proposedOid === beforeOid) return STACK_COPY.previewUnchangedOid
  if (isProvisionalBranch(props.preview, branchName)) return STACK_COPY.previewProvisionalOid(shortOid(proposedOid))
  return shortOid(proposedOid)
}

interface PreviewRow {
  branchName: string
  verdict: StackNodePreviewVerdict
  beforeOid: string
  afterOid: string
  mergeBaseCollapse: StackMergeBaseCollapse | null
}

const rows = computed<PreviewRow[]>(() => orderStackNodes(props.stack).map((node) => {
  const ref = affectedRefForBranch(props.preview, node.branchName)
  const beforeOid = ref === null ? (props.branchTips.get(node.branchName) ?? node.tipOid) : ref.currentOid
  const proposedOid = ref?.proposedOid ?? null
  return {
    branchName: node.branchName,
    verdict: verdictForBranch(props.preview, node.branchName),
    beforeOid: shortOid(beforeOid),
    afterOid: afterOidLabel(node.branchName, beforeOid, proposedOid),
    mergeBaseCollapse: mergeBaseCollapseForBranch(props.preview, node.branchName),
  }
}))

const movingRefCount = computed(() => stackPreviewMovingRefCount(props.preview))
const hasConflicts = computed(() => stackPreviewHasConflicts(props.preview))
const verdictCounts = computed(() => {
  const groups = groupStackPreviewByVerdict(props.preview)
  return (Object.keys(groups) as StackNodePreviewVerdict[])
    .filter((verdict) => groups[verdict].length > 0)
    .map((verdict) => ({ verdict, count: groups[verdict].length }))
})
const hasNextSteps = computed(() => props.nextSteps.pushBranches.length > 0 || props.nextSteps.retargetBranches.length > 0)
const hasGraph = computed(() => stackPreviewHasGraph(props.preview))
</script>

<template>
  <section data-ui="stacks.restack-preview" :aria-label="STACK_COPY.previewHeading" class="flex flex-col gap-gc-12">
    <GcSectionLabel :label="STACK_COPY.previewHeading" />
    <p data-stack-moving-refs class="text-gc-12 text-tx2">{{ STACK_COPY.previewMovingRefs(movingRefCount) }}</p>
    <ul v-if="verdictCounts.length > 0" class="flex flex-wrap gap-gc-8">
      <li
        v-for="entry in verdictCounts" :key="entry.verdict"
        :data-stack-verdict-count="entry.verdict" class="text-gc-12 text-tx3"
      >
        {{ STACK_COPY.previewVerdictCount(STACK_NODE_VERDICT_LABELS[entry.verdict], entry.count) }}
      </li>
    </ul>
    <p v-if="hasConflicts" role="status" data-stack-preview-conflicts class="text-gc-12 text-amber">
      {{ STACK_COPY.previewConflicts }}
    </p>
    <section v-if="hasGraph" data-stack-preview-graphs :aria-label="STACK_COPY.previewGraphHeading" class="flex flex-col gap-gc-6">
      <h3 class="text-gc-11_5 font-semibold uppercase text-tx3">{{ STACK_COPY.previewGraphHeading }}</h3>
      <div class="grid min-w-0 grid-cols-1 items-start gap-gc-16 lg:grid-cols-2">
        <GcStackPreviewGraph v-for="side in STACK_GRAPH_SIDES" :key="side" :preview="preview" :side="side" />
      </div>
      <ul class="flex flex-wrap gap-x-gc-16 gap-y-gc-4 text-gc-11_5 text-tx3">
        <li data-stack-graph-legend="unresolved">{{ STACK_COPY.previewGraphUnresolvedLegend }}</li>
        <li data-stack-graph-legend="join">{{ STACK_COPY.previewGraphJoinLegend }}</li>
      </ul>
    </section>
    <p v-if="rows.length === 0" class="text-gc-13 text-tx2">{{ STACK_COPY.previewEmpty }}</p>
    <div v-else class="grid grid-cols-2 gap-gc-16">
      <div class="flex flex-col gap-gc-6">
        <h3 class="text-gc-11_5 font-semibold uppercase text-tx3">{{ STACK_COPY.previewBefore }}</h3>
        <ol class="flex flex-col gap-gc-4">
          <li
            v-for="row in rows" :key="row.branchName"
            :data-stack-before="row.branchName"
            class="flex items-center gap-gc-8 rounded-gc-6 border border-bd px-gc-8 py-gc-6 font-mono text-gc-12_5 text-tx2"
          >
            <span class="min-w-0 flex-1 truncate">{{ row.branchName }}</span>
            <span class="shrink-0 text-tx3">{{ row.beforeOid }}</span>
          </li>
        </ol>
      </div>
      <div class="flex flex-col gap-gc-6">
        <h3 class="text-gc-11_5 font-semibold uppercase text-tx3">{{ STACK_COPY.previewAfter }}</h3>
        <ol class="flex flex-col gap-gc-4">
          <GcStackNodeRow
            v-for="row in rows" :key="row.branchName"
            :branch-name="row.branchName" :verdict="row.verdict" :trailing-oid="row.afterOid"
            :merge-base-collapse="row.mergeBaseCollapse"
          />
        </ol>
      </div>
    </div>
    <div class="flex flex-col gap-gc-6 border-t border-bd pt-gc-12">
      <h3 class="text-gc-11_5 font-semibold uppercase text-tx3">{{ STACK_COPY.previewNextSteps }}</h3>
      <p v-if="!hasNextSteps" data-stack-next-steps-empty class="text-gc-12 text-tx3">{{ STACK_COPY.previewNextStepsEmpty }}</p>
      <ul v-else class="flex flex-col gap-gc-4">
        <li v-for="branch in nextSteps.pushBranches" :key="`push-${branch}`" data-stack-next-step="push" class="text-gc-12_5 text-tx2">
          {{ STACK_COPY.previewPush(branch) }}
        </li>
        <li v-for="entry in nextSteps.retargetBranches" :key="`retarget-${entry.branchName}`" data-stack-next-step="retarget" class="text-gc-12_5 text-tx2">
          {{ STACK_COPY.previewRetarget(entry.branchName, entry.targetBranch) }}
        </li>
      </ul>
    </div>
    <GcButton
      data-stack-apply-restack variant="primary" :disabled="applying || blocked || rows.length === 0"
      @click="$emit('apply')"
    >
      {{ applying ? STACK_COPY.applying : STACK_COPY.applyPreview }}
    </GcButton>
  </section>
</template>
