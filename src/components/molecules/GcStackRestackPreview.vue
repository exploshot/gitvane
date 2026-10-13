<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { computed } from 'vue'

import GcConfirmationDialog from '@/components/molecules/GcConfirmationDialog.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcStackNodeRow from '@/components/molecules/GcStackNodeRow.vue'
import GcStackPreviewGraph from '@/components/molecules/GcStackPreviewGraph.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import type { StackNextSteps } from '@/composables/useStackPlan'
import {
  affectedRefForBranch,
  groupStackPreviewByVerdict,
  isProvisionalBranch,
  mergeBaseCollapseForBranch,
  orderStackNodes,
  stackPreviewHasConflicts,
  stackPreviewMovingRefCount,
  stackRefToBranchName,
  verdictForBranch,
} from '@/composables/useStackPlan'
import { STACK_GRAPH_SIDES, stackPreviewHasGraph } from '@/composables/useStackPreviewGraph'
import { STACK_MODE_COPY } from '@/constants/stackModes'
import { STACK_CONFIRMATION_HOOKS, STACK_CONFIRMATION_UI } from '@/constants/stackView'
import { shortOid } from '@/constants/oid'
import { STACK_COPY, STACK_NODE_VERDICT_LABELS } from '@/constants/stacks'
import type { Stack, StackMergeBaseCollapse, StackNodePreviewVerdict, StackPreview } from '@/types/generated/bindings'

const props = defineProps<{
  stack: Stack
  preview: StackPreview
  nextSteps: StackNextSteps
  applying: boolean
  blocked: boolean
  branchTips: ReadonlyMap<string, string>
}>()

defineEmits<{ apply: []; cancel: [] }>()

function afterOidLabel(branchName: string, beforeOid: string, proposedOid: string | null): string {
  if (proposedOid === null || proposedOid === beforeOid) return STACK_COPY.previewUnchangedOid
  if (isProvisionalBranch(props.preview, branchName)) return STACK_COPY.previewProvisionalOid(shortOid(proposedOid, 'compact'))
  return shortOid(proposedOid, 'compact')
}

interface PreviewRow {
  branchName: string
  parentBranch: string
  verdict: StackNodePreviewVerdict
  beforeOid: string
  afterOid: string
  mergeBaseCollapse: StackMergeBaseCollapse | null
}

const scope = computed(() => {
  if (props.preview.rootBranch === null) return new Set(props.stack.nodes.map((node) => node.branchName))
  const branches = new Set([props.preview.rootBranch])
  const pending = [props.preview.rootBranch]
  while (pending.length > 0) {
    const parent = pending.pop()
    for (const edge of props.stack.edges) {
      if (!edge.primary || edge.parentBranch !== parent || branches.has(edge.childBranch)) continue
      branches.add(edge.childBranch)
      pending.push(edge.childBranch)
    }
  }
  return branches
})

const rows = computed<PreviewRow[]>(() => orderStackNodes(props.stack).filter((node) => scope.value.has(node.branchName)).map((node) => {
  const ref = affectedRefForBranch(props.preview, node.branchName)
  const beforeOid = ref === null ? (props.branchTips.get(node.branchName) ?? node.tipOid) : ref.currentOid
  const proposedOid = ref?.proposedOid ?? null
  return {
    branchName: node.branchName,
    parentBranch: props.stack.edges.find((edge) => edge.childBranch === node.branchName && edge.primary)?.parentBranch ?? STACK_MODE_COPY.empty,
    verdict: verdictForBranch(props.preview, node.branchName),
    beforeOid: shortOid(beforeOid, 'compact'),
    afterOid: afterOidLabel(node.branchName, beforeOid, proposedOid),
    mergeBaseCollapse: mergeBaseCollapseForBranch(props.preview, node.branchName),
  }
}))

const scopedPreview = computed<StackPreview>(() => ({
  ...props.preview,
  nodes: props.preview.nodes.filter((node) => scope.value.has(node.branchName)),
  affectedRefs: props.preview.affectedRefs.filter((entry) => scope.value.has(stackRefToBranchName(entry.refName))),
  beforeEdges: props.preview.beforeEdges.filter((edge) => scope.value.has(edge.childBranch)),
  afterEdges: props.preview.afterEdges.filter((edge) => scope.value.has(edge.childBranch)),
}))
const scopedNextSteps = computed(() => ({
  pushBranches: props.nextSteps.pushBranches.filter((branch) => scope.value.has(branch)),
  retargetBranches: props.nextSteps.retargetBranches.filter((entry) => scope.value.has(entry.branchName)),
}))
const movingRefCount = computed(() => stackPreviewMovingRefCount(scopedPreview.value))
const hasConflicts = computed(() => stackPreviewHasConflicts(scopedPreview.value))
const verdictCounts = computed(() => {
  const groups = groupStackPreviewByVerdict(scopedPreview.value)
  return (Object.keys(groups) as StackNodePreviewVerdict[])
    .filter((verdict) => groups[verdict].length > 0)
    .map((verdict) => ({ verdict, count: groups[verdict].length }))
})
const hasNextSteps = computed(() => scopedNextSteps.value.pushBranches.length > 0 || scopedNextSteps.value.retargetBranches.length > 0)
const hasGraph = computed(() => stackPreviewHasGraph(scopedPreview.value))
</script>

<template>
  <section data-ui="stacks.restack-preview" :aria-label="STACK_COPY.previewHeading" class="flex flex-col gap-gc-12">
    <GcSectionHeader variant="eyebrow" :title="STACK_COPY.previewHeading" />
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
    <details v-if="hasGraph" data-stack-preview-graphs :aria-label="STACK_COPY.previewGraphHeading" class="flex flex-col gap-gc-6">
      <summary class="cursor-pointer text-gc-11_5 font-semibold uppercase text-tx3">{{ STACK_COPY.previewGraphHeading }}</summary>
      <div class="grid min-w-0 grid-cols-1 items-start gap-gc-16 lg:grid-cols-2">
        <GcStackPreviewGraph v-for="side in STACK_GRAPH_SIDES" :key="side" :preview="scopedPreview" :side="side" />
      </div>
      <ul class="flex flex-wrap gap-x-gc-16 gap-y-gc-4 text-gc-11_5 text-tx3">
        <li data-stack-graph-legend="unresolved">{{ STACK_COPY.previewGraphUnresolvedLegend }}</li>
        <li data-stack-graph-legend="join">{{ STACK_COPY.previewGraphJoinLegend }}</li>
      </ul>
    </details>
    <GcEmptyState v-if="rows.length === 0" icon="branch" :line="STACK_COPY.previewEmpty" />
    <div v-else class="overflow-x-auto rounded-gc-6 border border-bd">
      <table class="w-full text-left text-gc-12">
        <thead class="bg-bg2 text-tx3">
          <tr>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.step }}</th>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.parent }}</th>
            <th class="px-gc-8 py-gc-6">{{ STACK_COPY.previewBefore }}</th>
            <th class="px-gc-8 py-gc-6">{{ STACK_MODE_COPY.branch }} · {{ STACK_MODE_COPY.verdict }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="(row, index) in rows" :key="row.branchName" class="border-t border-bd">
            <td class="px-gc-8 py-gc-6 text-tx3">{{ index + 1 }}</td>
            <td class="px-gc-8 py-gc-6 font-mono text-tx2">{{ row.parentBranch }}</td>
            <td :data-stack-before="row.branchName" class="px-gc-8 py-gc-6 font-mono text-tx3"><GcOidToken :oid="row.beforeOid" mode="full" /></td>
            <td class="px-gc-4 py-gc-4">
              <ol>
                <GcStackNodeRow
                  :branch-name="row.branchName" :verdict="row.verdict" :trailing-oid="row.afterOid"
                  :merge-base-collapse="row.mergeBaseCollapse"
                />
              </ol>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <div class="flex flex-col gap-gc-6 border-t border-bd pt-gc-12">
      <GcSectionHeader variant="eyebrow" as="h3" :title="STACK_COPY.previewNextSteps" />
      <GcEmptyState v-if="!hasNextSteps" data-stack-next-steps-empty icon="check" :line="STACK_COPY.previewNextStepsEmpty" />
      <ul v-else class="flex flex-col gap-gc-4">
        <li v-for="branch in scopedNextSteps.pushBranches" :key="`push-${branch}`" data-stack-next-step="push" class="text-gc-12_5 text-tx2">
          {{ STACK_COPY.previewPush(branch) }}
        </li>
        <li v-for="entry in scopedNextSteps.retargetBranches" :key="`retarget-${entry.branchName}`" data-stack-next-step="retarget" class="text-gc-12_5 text-tx2">
          {{ STACK_COPY.previewRetarget(entry.branchName, entry.targetBranch) }}
        </li>
      </ul>
    </div>
    <GcConfirmationDialog
      :busy="applying"
      :confirm-disabled="blocked || rows.length === 0" :cancel-disabled="applying"
      :cancel-label="STACK_MODE_COPY.cancel"
      :confirm-label="applying ? STACK_COPY.applying : STACK_COPY.applyPreview"
      :ui="STACK_CONFIRMATION_UI.restack" :hooks="STACK_CONFIRMATION_HOOKS.restack" @confirm="$emit('apply')" @cancel="$emit('cancel')"
    />
  </section>
</template>
