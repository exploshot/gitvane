<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { computed } from 'vue'

import type { StackPreviewGraphSide } from '@/composables/useStackPreviewGraph'
import {
  computeStackPreviewGraph,
  STACK_GRAPH_LABEL_GAP,
  STACK_GRAPH_NODE_RADIUS,
  stackPreviewGraphEdgesFor,
} from '@/composables/useStackPreviewGraph'
import {
  STACK_COPY,
  STACK_GRAPH_TONE_MARK_CLASSES,
  STACK_NODE_VERDICT_LABELS,
  STACK_NODE_VERDICT_TONES,
} from '@/constants/stacks'
import type { StackNodePreviewVerdict, StackPreview } from '@/types/generated/bindings'

const props = defineProps<{
  preview: StackPreview
  side: StackPreviewGraphSide
}>()

const graph = computed(() =>
  computeStackPreviewGraph(props.side, stackPreviewGraphEdgesFor(props.preview, props.side), props.preview.nodes))

const heading = computed(() =>
  props.side === 'before' ? STACK_COPY.previewGraphBefore : STACK_COPY.previewGraphAfter)

const labelOffset = STACK_GRAPH_NODE_RADIUS + STACK_GRAPH_LABEL_GAP

function markClass(verdict: StackNodePreviewVerdict): string {
  return STACK_GRAPH_TONE_MARK_CLASSES[STACK_NODE_VERDICT_TONES[verdict]]
}

function nodeTitle(branchName: string, verdict: StackNodePreviewVerdict, unresolved: boolean): string {
  const label = STACK_NODE_VERDICT_LABELS[verdict]
  return unresolved
    ? STACK_COPY.previewGraphUnresolvedNode(branchName, label)
    : STACK_COPY.previewGraphNode(branchName, label)
}

function edgeTitle(childBranch: string, parentBranch: string, primary: boolean): string {
  return primary
    ? STACK_COPY.previewGraphParentEdge(childBranch, parentBranch)
    : STACK_COPY.previewGraphJoinEdge(childBranch, parentBranch)
}
</script>

<template>
  <figure :data-stack-graph="side" class="flex min-w-0 flex-col gap-gc-6">
    <figcaption><GcSectionHeader variant="eyebrow" as="span" :title="heading" /></figcaption>
    <svg
      :data-stack-graph-canvas="side" :viewBox="`0 0 ${graph.width} ${graph.height}`"
      :width="graph.width" :height="graph.height"
      :aria-label="heading" role="img" preserveAspectRatio="xMinYMin meet" class="h-auto max-w-full shrink-0"
    >
      <path
        v-for="edge in graph.edges" :key="`${edge.childBranch}|${edge.parentBranch}`"
        :data-stack-graph-edge-child="edge.childBranch" :data-stack-graph-edge-parent="edge.parentBranch"
        :data-stack-graph-edge-kind="edge.primary ? 'parent' : 'join'" :data-stack-graph-side="side"
        :d="edge.path" fill="none"
        class="stroke-current [stroke-width:1.5]"
        :class="edge.primary ? 'text-bd2' : 'text-tx3 [stroke-dasharray:4_3]'"
      >
        <title v-text="edgeTitle(edge.childBranch, edge.parentBranch, edge.primary)" />
      </path>
      <g
        v-for="node in graph.nodes" :key="node.branchName"
        :data-stack-graph-node="node.branchName" :data-stack-graph-side="side"
        :data-stack-graph-verdict="node.verdict" :data-stack-graph-unresolved="String(node.unresolved)"
        :class="markClass(node.verdict)"
      >
        <title v-text="nodeTitle(node.branchName, node.verdict, node.unresolved)" />
        <circle
          :cx="node.x" :cy="node.y" :r="STACK_GRAPH_NODE_RADIUS"
          class="stroke-current [stroke-width:1.5]"
          :class="node.unresolved ? 'fill-none [stroke-dasharray:2_2]' : 'fill-current'"
        />
        <text
          :x="node.x + labelOffset" :y="node.y"
          dominant-baseline="middle" class="fill-current font-mono text-gc-11_5"
        >{{ STACK_COPY.previewGraphLabel(node.branchName) }}</text>
      </g>
    </svg>
  </figure>
</template>
