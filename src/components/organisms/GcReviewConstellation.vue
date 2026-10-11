<script setup lang="ts">
import { provide } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCanvasControls from '@/components/molecules/GcCanvasControls.vue'
import GcCanvasHost from '@/components/organisms/GcCanvasHost.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcCanvasMinimap from '@/components/molecules/GcCanvasMinimap.vue'
import GcReviewDensityControl from '@/components/molecules/GcReviewDensityControl.vue'
import GcReviewStackRail from '@/components/organisms/GcReviewStackRail.vue'
import GcReviewConstellationEdges from '@/components/molecules/GcReviewConstellationEdges.vue'
import GcReviewConstellationLegend from '@/components/molecules/GcReviewConstellationLegend.vue'
import GcReviewConstellationFoldNode from '@/components/molecules/GcReviewConstellationFoldNode.vue'
import GcReviewCanvasCard from '@/components/organisms/GcReviewCanvasCard.vue'
import GcReviewCommentableDiff from '@/components/organisms/GcReviewCommentableDiff.vue'
import GcReviewConstellationToolbar from '@/components/molecules/GcReviewConstellationToolbar.vue'
import { useReviewConstellationController } from '@/composables/useReviewConstellationController'
import { reviewConstellationKey } from '@/composables/reviewConstellationContext'
import type { ReviewConstellationProps, ReviewConstellationEvents } from '@/composables/reviewConstellationTypes'
import { REVIEW_ANALYSIS_COPY, REVIEW_ANALYSIS_ICONS, REVIEW_CANVAS_ARIA, REVIEW_CANVAS_NODE_COPY as nodeCopy, REVIEW_CONSTELLATION_COPY as copy } from '@/constants/reviewAnalysis'
import { REVIEW_CANVAS_CARD_PREVIEW_LINES } from '@/constants/reviewCanvas'

const props = withDefaults(defineProps<ReviewConstellationProps>(), {
  expandedNodeKeysByStackId: () => new Map(),
  selectedStackId: null,
  densityBusy: false,
  loading: false,
  analyzing: false,
  progress: null,
  error: null,
  recovery: null,
  repositoryUnavailable: false,
  canRecover: false,
  recovering: false,
  fileDiffs: () => ({}),
  reviewTabId: null,
  baseOid: null,
  headOid: null,
  comments: () => [],
  prAuthor: '',
  localAnalysisMode: false,
  manifest: null,
  pageErrors: () => ({}),
  pageLoading: () => ({}),
  pageRecoveries: () => ({}),
})
const emit = defineEmits<ReviewConstellationEvents>()
defineSlots<{ detail?(): unknown }>()
const state = useReviewConstellationController(props, emit)
provide(reviewConstellationKey, state)
const { view, canvasRef, announcement, steps, stepCounter, currentStepId, stacks,
  positionLabel, actionLabel, actionDisabled, emptyLine, emptyDetail, primaryAction, layout,
  minimapVisible, minimapOpen, viewport, selectedFileId, foldedSectionIds,
  chooseDensity, selectFile, chooseStack, stackForStep,
  centerFromMinimap, zoomPercent, zoomOut, zoomIn, toggleMinimap, minimapNodes,
  markCurrentRead, selectNode, nextStep, previousStep, nextFile, previousFile,
  moveStack, toggleExpandCurrent, panStyle, stageStyle, simplified, placedCards,
  isExpanded, nodePositions, nodeStyle, onNodeKeydown, setHoveredNode,
  compactTitle, activateCompactCard, tileLabelStyle, tileLabelVisible, goToStep,
  diffFor, pathByFileId, stepDisabled, toggleExpanded, stepFrom, hasLongDiff,
  openDetailFromCanvasTrigger, anchorOf, unfold } = state

defineExpose({ chooseDensity, markCurrentRead, selectNode, nextStep, previousStep, nextFile,
  previousFile, nextStack: () => moveStack(1), previousStack: () => moveStack(-1),
  toggleExpandCurrent, zoomIn, zoomOut, zoomToFit: () => viewport.fitToView() })
</script>

<template>
  <section
    class="review-constellation"
    :aria-label="copy.canvas"
  >
    <aside
      v-if="!repositoryUnavailable"
      class="review-rail"
      role="group"
      :aria-label="copy.toolbar"
    >
      <GcReviewDensityControl
        class="review-rail-density"
        :density="density"
        :shown="view.visibleCount.value"
        :folded="view.foldedCount.value"
        :busy="analysis === null || densityBusy"
        @update:density="chooseDensity"
      />
      <GcReviewStackRail
        v-if="analysis"
        class="review-rail-stacks"
        :analysis="analysis"
        :manifest="manifest"
        :page-errors="pageErrors"
        :page-loading="pageLoading"
        :page-recoveries="pageRecoveries"
        :selected-stack-id="selectedStackId ?? (currentStepId === null ? null : stackForStep(currentStepId)?.id ?? null)"
        :selected-file-id="selectedFileId"
        :folded-section-ids="foldedSectionIds"
        @select-file="selectFile"
        @select="chooseStack"
        @request-ordinal="emit('requestOrdinal', $event)"
      />
    </aside>
    <GcCanvasHost
      ref="canvasRef"
      class="review-canvas"
      :aria-busy="progress !== null && progress.phase !== 'complete'"
    >
      <div v-if="repositoryUnavailable" class="review-constellation-empty">
        <GcEmptyState :icon="REVIEW_ANALYSIS_ICONS.noPlan" :line="emptyLine" :detail="emptyDetail" />
        <GcButton variant="ghost" @click="emit('linkRepository')">{{ actionLabel }}</GcButton>
      </div>
      <div v-else-if="selectedStackId !== null && manifest?.stackIds.includes(selectedStackId) && !stacks.some(stack => stack.id === selectedStackId)"
        class="review-constellation-empty">
        <GcButton v-if="pageRecoveries[manifest?.stackIds.indexOf(selectedStackId) ?? -1] === 'retry'" @click="emit('requestOrdinal', manifest?.stackIds.indexOf(selectedStackId) ?? 0)">{{ copy.pageRetry }}</GcButton>
        <GcButton v-else-if="pageRecoveries[manifest?.stackIds.indexOf(selectedStackId) ?? -1] === 'reanalyze'" @click="emit('analyze')">{{ REVIEW_ANALYSIS_COPY.reanalyze }}</GcButton>
      </div>
      <div
        v-else-if="layout.nodes.length === 0"
        class="review-constellation-empty"
      >
        <GcEmptyState
          :icon="REVIEW_ANALYSIS_ICONS.noPlan"
          :line="emptyLine"
          :detail="emptyDetail"
        />
        <GcButton
          v-if="error === null || recovery === 'linkLocalRepository' || canRecover"
          variant="ghost"
          :disabled="actionDisabled"
          @click="primaryAction"
        >
          {{ actionLabel }}
        </GcButton>
      </div>
      <template v-else>
        <div class="review-canvas-pan" :style="panStyle">
        <div class="review-canvas-stage" :class="{ panning: viewport.isPanning.value, simplified }"
          role="tree" :aria-label="REVIEW_CANVAS_ARIA.tree" :style="stageStyle">
          <GcReviewConstellationLegend />
          <GcReviewConstellationEdges />
  <div
    v-for="placed in placedCards"
    :key="placed.node.id"
    class="review-constellation-node"
    :class="{ expanded: isExpanded(placed.node.id), current: placed.node.id === currentStepId }"
    role="treeitem"
    :data-review-canvas-node="placed.node.id"
    :aria-level="placed.node.depth + 1"
    :aria-setsize="layout.nodes.length"
    :aria-posinset="nodePositions.get(placed.node.id)"
    :aria-selected="placed.node.id === currentStepId"
    :aria-expanded="placed.card.kind === 'section' ? isExpanded(placed.node.id) : undefined"
    :tabindex="placed.node.id === currentStepId ? 0 : -1"
    :style="nodeStyle(placed.node)"
    @keydown.self="onNodeKeydown(placed.node.id, $event)"
    @mouseenter="setHoveredNode(placed.node.id)"
    @mouseleave="setHoveredNode(null)"
  >
    <GcButton size="content" variant="ghost"
      v-if="simplified"
      type="button"
      class="review-canvas-tile"
      :data-review-canvas-file="placed.card.kind === 'file' ? placed.card.file.id : undefined"
      :title="compactTitle(placed.card)"
      :aria-label="compactTitle(placed.card)"
      @click="activateCompactCard(placed.card)"
    >
      <span v-if="placed.card.kind !== 'fold'" class="review-canvas-tile-step" :style="tileLabelStyle">{{ steps.indexOf(placed.node.id) + 1 }}</span>
      <span v-if="tileLabelVisible(placed.node)" :style="tileLabelStyle">{{ compactTitle(placed.card) }}</span>
    </GcButton>
    <GcButton size="content" variant="ghost"
      v-else-if="placed.card.kind === 'file'"
      type="button"
      class="review-constellation-file"
      :data-review-canvas-file="placed.card.file.id"
      @click="goToStep(steps.indexOf(placed.node.id))"
    >
      <span class="review-constellation-path">
        {{ steps.indexOf(placed.node.id) + 1 }} ·
        {{ placed.card.file.path }}
      </span>

    </GcButton>
    <template v-else-if="placed.card.kind === 'section'">
      <GcReviewCanvasCard
        :section="placed.card.section"
        :density="density"
        :step-number="steps.indexOf(placed.node.id) + 1"
        :diff="diffFor(placed.card.fileId)"
        :diff-loading="fileDiffs[placed.card.fileId]?.loading ?? false"
        :diff-error="fileDiffs[placed.card.fileId]?.error ?? null"
        :file-id="placed.card.fileId"
        :path="pathByFileId.get(placed.card.fileId) ?? placed.card.fileId"
        :active="placed.node.id === currentStepId"
        :current="placed.node.id === currentStepId"
        :expanded="isExpanded(placed.node.id)"
        :step-prev-disabled="stepDisabled(placed.node.id, -1)"
        :step-next-disabled="stepDisabled(placed.node.id, 1)"
        :full-detail-available="hasLongDiff(diffFor(placed.card.fileId))"
        @activate="goToStep(steps.indexOf(placed.node.id))"
        @update:expanded="toggleExpanded(placed.node.id)"
        @step-prev="stepFrom(placed.node.id, -1)"
        @step-next="stepFrom(placed.node.id, 1)"
        @open-detail="openDetailFromCanvasTrigger($event, placed.node.id, placed.card.section, diffFor(placed.card.fileId))"
      >
        <template #expanded>
          <div
    class="review-canvas-node-diff"
    data-review-canvas-diff
    :aria-busy="!fileDiffs[placed.card.fileId]?.error && (fileDiffs[placed.card.fileId]?.loading || diffFor(placed.card.fileId) === null)"
          >
    <div v-if="diffFor(placed.card.fileId) === null" class="review-canvas-expanded-pending" :aria-label="nodeCopy.diffLoading">
      <span v-for="line in REVIEW_CANVAS_CARD_PREVIEW_LINES" :key="line" class="review-canvas-expanded-skeleton-line" aria-hidden="true" />
    </div>
    <div
      v-else-if="diffFor(placed.card.fileId) !== null && (diffFor(placed.card.fileId)?.hunks.length ?? 0) > 0"
      class="review-canvas-node-diff-content"
    >
      <GcReviewCommentableDiff
        bounded
        embedded-dependency-pane
        :dependency-visible-rect="viewport.visibleRect.value"
        :hunks="diffFor(placed.card.fileId)?.hunks ?? []"
        :changed-ranges="placed.card.section.changedLineRanges"
        :path="pathByFileId.get(placed.card.fileId) ?? placed.card.fileId"
        :context-key="placed.node.id"
        :selected-anchor="anchorOf(placed.card.section)"
        :review-tab-id="reviewTabId"
        :base-oid="baseOid"
        :head-oid="headOid"
        :comments="comments"
        :pr-author="prAuthor"
        :local-analysis-mode="localAnalysisMode"
        @dependency-details="emit('dependencyDetails', $event)"
      />
    </div>
    <p v-else-if="diffFor(placed.card.fileId) !== null">{{ nodeCopy.diffEmpty }}</p>
          </div>
        </template>
      </GcReviewCanvasCard>
    </template>
    <GcReviewConstellationFoldNode
      v-else
      :group="placed.card.group"
      :preview-title="placed.card.previewTitle"
      @unfold="unfold"
    />
  </div>
        </div>
        </div>
        <div class="review-canvas-overlay">
          <GcReviewConstellationToolbar />
      <GcCanvasMinimap
        v-if="minimapVisible && minimapOpen"
        class="review-canvas-minimap-slot"
        :nodes="minimapNodes"
        :selected-id="currentStepId"
        :content-width="layout.width"
        :content-height="layout.height"
        :visible-rect="viewport.visibleRect.value"
        @center="centerFromMinimap"
      />

          <GcCanvasControls
            class="review-canvas-zoom"
            :zoom-percent="zoomPercent"
            :minimap="minimapVisible"
            :minimap-open="minimapOpen"
            @zoom-out="zoomOut"
            @fit="viewport.fitToView"
            @zoom-in="zoomIn"
            @toggle-minimap="toggleMinimap"
          />
          <p
            class="review-constellation-step"
            data-review-canvas-pill
            :aria-label="positionLabel"
          >
            {{ stepCounter }}
          </p>
        </div>
      </template>
    </GcCanvasHost>
    <div class="review-detail-column">
      <slot name="detail" />
    </div>
    <p
      class="review-constellation-announcement"
      aria-live="polite"
    >
      {{ announcement }}
    </p>
  </section>
</template>

<style scoped>
.review-constellation {
  --gc-review-skim: var(--gc-tx2);
  --gc-review-kind-noise: var(--gc-tx2);
  display: grid;
  width: 100%;
  height: 100%;
  min-height: 0;
  grid-template-columns: var(--gc-review-rail-width) minmax(0, 1fr) auto;
  grid-template-rows: minmax(0, 1fr);
}
.review-rail {
  display: flex;
  min-width: 0;
  min-height: 0;
  flex-direction: column;
  gap: var(--gc-size-8);
  border-right: var(--gc-size-1) solid var(--gc-bd);
  padding: var(--gc-size-8);
  overflow-y: auto;
}
.review-rail-density { flex: none; }
.review-rail-stacks {
  min-height: 0;
  flex: 1 1 auto;
  overflow-y: auto;
  align-content: start;
}
.review-canvas {
  position: relative;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
  background: var(--gc-review-canvas-bg);
  background-image:
    radial-gradient(var(--gc-review-canvas-grid) var(--gc-size-1), transparent var(--gc-size-1));
  background-size: var(--gc-review-canvas-grid-size) var(--gc-review-canvas-grid-size);
  touch-action: none;
}
.review-canvas-pan {
  position: absolute;
  inset: 0 auto auto 0;
}
.review-canvas-stage { position: relative; }
.review-canvas-stage.panning { cursor: grabbing; }
.review-canvas-overlay {
  position: absolute;
  inset: 0;
  display: grid;
  align-content: space-between;
  justify-items: end;
  padding: var(--gc-size-10);
  pointer-events: none;
}
.review-canvas-zoom { position: absolute; top: var(--gc-size-48); right: var(--gc-size-10); }
.review-canvas-minimap-slot {
  position: absolute;
  bottom: var(--gc-size-10);
  right: var(--gc-size-10);
  pointer-events: auto;
  background: var(--gc-panel);
  z-index: 2;
}
.review-constellation-empty {
  display: flex;
  height: 100%;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--gc-size-12);
  padding: var(--gc-size-24);
  color: var(--gc-tx2);
  font-size: var(--gc-size-12_5);
  text-align: center;
}
.review-constellation-step {
  position: absolute;
  bottom: var(--gc-size-10);
  left: var(--gc-size-10);
  justify-self: start;
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius);
  background: var(--gc-review-overlay-bg);
  padding: var(--gc-size-2) var(--gc-size-8);
  color: var(--gc-tx2);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11_5);
  font-variant-numeric: tabular-nums;
  pointer-events: auto;
}
.review-constellation-relation-status {
  justify-self: start;
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius);
  background: var(--gc-review-overlay-bg);
  padding: var(--gc-size-2) var(--gc-size-8);
  color: var(--gc-tx2);
  font-size: var(--gc-size-11_5);
  pointer-events: auto;
}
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
.review-constellation-node {
  position: absolute;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  transition: left var(--gc-review-motion-pan) ease-out, top var(--gc-review-motion-pan) ease-out;
}
.review-constellation-node:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-constellation-node.current { z-index: 2; }
.review-constellation-node.expanded {
  z-index: 3;
  border-radius: var(--gc-review-node-radius);
  background: var(--gc-review-node-bg);
  box-shadow: var(--gc-review-node-shadow-lift);
}
.review-canvas-node-diff {
  display: flex;
  min-height: 0;
  flex: 1;
  flex-direction: column;
  color: var(--gc-tx2);
  font-size: var(--gc-size-11);
  user-select: text;
}
.review-canvas-expanded-pending { display: grid; align-content: start; gap: var(--gc-size-8); height: 100%; }
.review-canvas-expanded-skeleton-line { height: var(--gc-size-12); border-radius: var(--gc-size-4); background: var(--gc-elev2); }
.review-canvas-tile {
  display: flex;
  align-items: center;
  gap: var(--gc-size-8);
  width: 100%;
  height: 100%;
  overflow: hidden;
  border: 0;
  border-radius: 0;
  background: transparent;
  padding: var(--gc-size-8);
  color: var(--gc-tx);
  text-align: left;
  text-overflow: ellipsis;
  white-space: nowrap;
  cursor: pointer;
}
.review-canvas-tile-step {
  flex-shrink: 0;
  border-radius: var(--gc-size-4);
  background: var(--gc-acbg);
  color: var(--gc-ac2);
  padding: 0 var(--gc-size-4);
  font-weight: 600;
}
.review-canvas-tile:focus-visible,
.review-constellation-file:focus-visible {
  outline: var(--gc-size-2) solid var(--gc-ac);
  outline-offset: var(--gc-size-1);
}
.review-constellation-file {
  display: grid;
  width: 100%;
  height: 100%;
  align-content: center;
  gap: var(--gc-size-6);
  border: var(--gc-size-1) solid var(--gc-review-node-border);
  border-radius: var(--gc-review-node-radius);
  background: var(--gc-elev2);
  padding: var(--gc-size-8) var(--gc-size-12);
  text-align: left;
  cursor: pointer;
}
.review-constellation-path {
  overflow: hidden;
  color: var(--gc-tx2);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.review-constellation-view { display: inline-flex; gap: var(--gc-size-2); }
.review-constellation-view button {
  border-radius: var(--gc-size-6);
  padding: var(--gc-size-2) var(--gc-size-8);
  color: var(--gc-tx2);
  font-size: var(--gc-size-10_5);
}
.review-constellation-view button[aria-pressed='true'] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.review-constellation-view button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-detail-column { display: flex; min-width: 0; min-height: 0; }
.review-constellation-announcement {
  position: absolute;
  width: var(--gc-size-1);
  height: var(--gc-size-1);
  overflow: hidden;
  clip: rect(0 0 0 0);
  white-space: nowrap;
}
@media (max-width: 900px) {
  .review-constellation { grid-template-columns: minmax(0, 1fr); }
  .review-rail { display: none; }
  .review-detail-column { position: absolute; inset: 0; z-index: 4; }
}
.review-canvas-toolbar {
  display: flex; align-items: center; justify-content: space-between;
  width: 100%; gap: var(--gc-size-12); padding: var(--gc-size-8);
  border-bottom: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel);
  font-size: var(--gc-size-12); pointer-events: auto;
}
.review-rereview-banner {
  position: absolute; top: var(--gc-size-48); left: var(--gc-size-16);
  display: flex; gap: var(--gc-size-12); max-width: calc(100% - var(--gc-size-96));
  padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-amber);
  border-radius: var(--gc-size-8); background: var(--gc-panel); color: var(--gc-amber);
  font-size: var(--gc-size-12); pointer-events: auto;
}
.review-stack-label {
  position: absolute; padding-top: var(--gc-size-8); overflow: hidden;
  border-top: var(--gc-size-1) solid var(--gc-bd);
  color: var(--gc-tx2); font-size: var(--gc-size-11); text-overflow: ellipsis; white-space: nowrap;
}
.review-stack-label.source { transform: translateY(-100%); border-top: 0; padding-bottom: var(--gc-size-8); }
.review-edge-label { fill: var(--gc-tx2); font-size: var(--gc-size-10); text-anchor: middle; paint-order: stroke; stroke: var(--gc-review-canvas-bg); stroke-width: var(--gc-size-4); stroke-linejoin: round; }
</style>
