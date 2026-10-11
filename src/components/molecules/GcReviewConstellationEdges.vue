<script setup lang="ts">
import GcCanvasEdgePath from '@/components/atoms/GcCanvasEdgePath.vue'
import { useReviewConstellationContext } from '@/composables/reviewConstellationContext'
import { REVIEW_CANVAS_EDGE_LABEL_MAX_CHARS } from '@/constants/reviewCanvas'
import { REVIEW_CONSTELLATION_DESIGN_COPY as designCopy } from '@/constants/reviewConstellation'
const { layout, overviewPaths, visibleEdges, visibleRelationEdges, activeEdgeIds,
  activeRelationEdgeIds, relationEdgeStyle, detailedEdges, props } = useReviewConstellationContext()
</script>

<template>
  <svg
    class="review-constellation-edges"
    :width="layout.width"
    :height="layout.height"
    aria-hidden="true"
  >
    <path
      v-for="overview in overviewPaths"
      :key="overview.priority"
      class="review-canvas-overview"
      :d="overview.path"
      fill="var(--gc-review-node-bg)"
      :stroke="`var(--gc-review-${overview.priority})`"
      stroke-width="var(--gc-size-2)"
    />
    <defs>
      <marker
        id="review-constellation-arrow"
        class="review-constellation-arrow"
        markerWidth="8"
        markerHeight="8"
        refX="7"
        refY="4"
        orient="auto"
      >
        <path d="M 0 0 L 8 4 L 0 8 z" />
      </marker>
    </defs>
    <GcCanvasEdgePath
      v-for="edge in visibleEdges"
      :key="edge.id"
      class="review-constellation-edge"
      :class="{ active: activeEdgeIds.has(edge.id) }"
      :d="detailedEdges ? edge.path : edge.straightPath"
      :stroke="activeEdgeIds.has(edge.id) ? 'var(--gc-review-edge-active)' : 'var(--gc-review-edge)'"
      :width="activeEdgeIds.has(edge.id) ? 'var(--gc-size-1_5)' : 'var(--gc-size-1)'"
      marker-end="url(#review-constellation-arrow)"
    />
    <text v-for="edge in visibleEdges.filter(edge => detailedEdges && props.density !== '0.1x' && edge.explanation !== null)" :key="`label:${edge.id}`"
      class="review-edge-label" :x="edge.labelX" :y="edge.labelY">
      <title>{{ edge.explanation }}</title>{{ designCopy.edgeLabel(edge.explanation ?? '', REVIEW_CANVAS_EDGE_LABEL_MAX_CHARS) }}
    </text>
    <path
      v-for="edge in visibleRelationEdges"
      :key="edge.id"
      :data-review-canvas-relation-edge="edge.id"
      class="review-constellation-relation-edge"
      :class="[`review-constellation-relation-edge-${edge.kind}`, { active: activeRelationEdgeIds.has(edge.id) }]"
      :style="relationEdgeStyle(edge)"
      :d="edge.path"
    />
  </svg>
</template>

<style scoped>
.review-constellation-edges { position: absolute; inset: 0; pointer-events: none; }
.review-constellation-edge { stroke-linecap: round; }
.review-constellation-edge.active { opacity: 1; }
.review-constellation-arrow path { fill: var(--gc-review-edge); stroke: none; }
.review-constellation-relation-edge {
  fill: none;
  stroke: var(--gc-review-edge);
  stroke-width: var(--gc-size-1);
  stroke-linecap: round;
  opacity: var(--gc-review-relation-edge-opacity);
  transition: opacity var(--gc-review-motion) ease-out, stroke var(--gc-review-motion) ease-out;
}
.review-constellation-relation-edge.active {
  stroke: var(--gc-review-edge-active);
  stroke-width: var(--gc-size-1_5);
  opacity: 1;
}
@media (prefers-reduced-motion: reduce) {
  .review-constellation-relation-edge { transition: none; }
}
.review-edge-label { fill: var(--gc-tx2); font-size: var(--gc-size-10); text-anchor: middle; paint-order: stroke; stroke: var(--gc-review-canvas-bg); stroke-width: var(--gc-size-4); stroke-linejoin: round; }
</style>
