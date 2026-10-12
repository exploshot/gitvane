<script setup lang="ts">
import { provide } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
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
import { BACKGROUND_TASK_PERCENT } from '@/constants/backgroundTasks'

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
const { canvasRef, announcement, steps, stepCounter, stepTotal, foldedCount, currentStepId, stacks,
  positionLabel, actionLabel, actionDisabled, emptyLine, emptyDetail, primaryAction, layout,
  busy, progressDetail, progressPercent,
  minimapVisible, minimapOpen, viewport, selectedFileId, foldedSectionIds,
  chooseDensity, selectFile, chooseStack, stackForStep,
  centerFromMinimap, zoomPercent, zoomOut, zoomIn, toggleMinimap, minimapNodes,
  markCurrentRead, selectNode, nextStep, previousStep, nextFile, previousFile,
  moveStack, toggleExpandCurrent, stageStyle, simplified, placedCards,
  isExpanded, nodePositions, nodeStyle, onNodeKeydown, setHoveredNode,
  compactTitle, compactSummary, compactDirectory, activateCompactCard, tileLabelStyle, tileControlStyle, tileLabelVisible, goToStep,
  diffFor, stepDisabled, toggleExpanded, stepFrom,
  openFullDiff, pathFor, anchorOf, unfold } = state

defineExpose({ chooseDensity, markCurrentRead, selectNode, nextStep, previousStep, nextFile,
  previousFile, nextStack: () => moveStack(1), previousStack: () => moveStack(-1),
  toggleExpandCurrent, zoomIn, zoomOut, zoomToFit: () => viewport.fitToView() })
</script>

<template>
  <section
    class="review-constellation"
    :class="{ 'has-rail': analysis !== null && !repositoryUnavailable }"
    :aria-label="copy.canvas"
  >
    <aside
      v-if="analysis !== null && !repositoryUnavailable"
      class="review-rail"
      role="group"
      :aria-label="copy.toolbar"
    >
      <GcReviewDensityControl
        class="review-rail-density"
        :density="density"
        :shown="stepTotal"
        :folded="foldedCount"
        :busy="densityBusy"
        @update:density="chooseDensity"
      />
      <GcReviewStackRail
        class="review-rail-stacks"
        :analysis="analysis"
        :manifest="manifest"
        :page-errors="pageErrors"
        :page-loading="pageLoading"
        :page-recoveries="pageRecoveries"
        :selected-stack-id="selectedStackId"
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
      :aria-busy="busy"
    >
      <div v-if="busy && analysis === null" class="review-constellation-empty" role="status" data-review-analysis-progress>
        <p>{{ progressDetail }}</p>
        <progress :value="progressPercent" :max="BACKGROUND_TASK_PERCENT" :aria-label="progressDetail" />
      </div>
      <div v-else-if="repositoryUnavailable" class="review-constellation-empty">
        <GcEmptyState :icon="REVIEW_ANALYSIS_ICONS.noPlan" :line="emptyLine" :detail="emptyDetail" />
        <GcButton variant="primary" @click="emit('linkRepository')">{{ actionLabel }}</GcButton>
      </div>
      <div v-else-if="selectedStackId !== null && manifest?.stackIds.includes(selectedStackId) && !stacks.some(stack => stack.id === selectedStackId)"
        class="review-constellation-empty">
        <GcEmptyState :icon="REVIEW_ANALYSIS_ICONS.noPlan" :line="emptyLine" />
        <GcButton v-if="pageRecoveries[manifest?.stackIds.indexOf(selectedStackId) ?? -1] === 'retry'" variant="primary" @click="emit('requestOrdinal', manifest?.stackIds.indexOf(selectedStackId) ?? 0)">{{ copy.pageRetry }}</GcButton>
        <GcButton v-else-if="pageRecoveries[manifest?.stackIds.indexOf(selectedStackId) ?? -1] === 'reanalyze'" variant="primary" @click="emit('analyze')">{{ REVIEW_ANALYSIS_COPY.reanalyze }}</GcButton>
        <GcButton v-else variant="primary" :disabled="actionDisabled" @click="primaryAction">{{ actionLabel }}</GcButton>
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
          variant="primary"
          :disabled="actionDisabled"
          @click="primaryAction"
        >
          {{ actionLabel }}
        </GcButton>
      </div>
      <template v-else>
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
    <template v-if="simplified && !isExpanded(placed.node.id)">
    <GcButton unstyled
      type="button"
      class="review-canvas-tile"
      :data-review-canvas-file="placed.card.kind === 'file' ? placed.card.file.id : undefined"
      :title="compactTitle(placed.card)"
      :aria-label="compactTitle(placed.card)"
      @click="activateCompactCard(placed.card)"
    >
      <span class="review-canvas-tile-copy" :style="tileLabelStyle">
        <strong class="review-canvas-tile-name">{{ compactTitle(placed.card) }}</strong>
        <span v-if="tileLabelVisible(placed.node) && compactDirectory(placed.card)" class="review-canvas-tile-directory">{{ compactDirectory(placed.card) }}</span>
        <span v-if="tileLabelVisible(placed.node) && compactSummary(placed.card) !== null" class="review-canvas-tile-summary">{{ compactSummary(placed.card) }}</span>
      </span>
    </GcButton>
    <GcButton v-if="placed.card.kind === 'section'"
      size="roundIcon" variant="roundSurface" type="button"
      class="review-canvas-tile-expand"
      :style="tileControlStyle"
      :aria-label="REVIEW_ANALYSIS_COPY.toggleSection(placed.card.section.title, false)"
      :aria-expanded="false"
      @click.stop="toggleExpanded(placed.node.id)"
    ><GcIcon name="chevron" size="tiny" /></GcButton>
    </template>
    <GcButton unstyled
      v-else-if="placed.card.kind === 'file'"
      type="button"
      class="review-constellation-file"
      :data-review-canvas-file="placed.card.file.id"
      @click="goToStep(steps.indexOf(placed.node.id))"
    >
      <span class="review-constellation-path" :title="placed.card.file.path">
        <strong class="review-constellation-file-name">{{ placed.card.file.path.split('/').at(-1) }}</strong>
        <span class="review-constellation-file-directory">{{ placed.card.file.path.slice(0, placed.card.file.path.lastIndexOf('/') + 1) }}</span>
      </span>
      <span class="review-constellation-file-summary">{{ placed.card.file.explanation }}</span>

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
        :path="pathFor(placed.card.fileId)"
        :active="placed.node.id === currentStepId"
        :current="placed.node.id === currentStepId"
        :expanded="isExpanded(placed.node.id)"
        :step-prev-disabled="stepDisabled(placed.node.id, -1)"
        :step-next-disabled="stepDisabled(placed.node.id, 1)"
        @activate="goToStep(steps.indexOf(placed.node.id))"
        @update:expanded="toggleExpanded(placed.node.id)"
        @step-prev="stepFrom(placed.node.id, -1)"
        @step-next="stepFrom(placed.node.id, 1)"
        @open-detail="openFullDiff(placed.card.section, placed.card.fileId)"
      >
        <template #expanded>
          <div
    class="review-canvas-node-diff"
    data-review-canvas-diff
    :aria-busy="!fileDiffs[placed.card.fileId]?.error && (fileDiffs[placed.card.fileId]?.loading || diffFor(placed.card.fileId) === null)"
          >
    <div v-if="diffFor(placed.card.fileId) === null && !fileDiffs[placed.card.fileId]?.error" class="review-canvas-expanded-pending" :aria-label="nodeCopy.diffLoading">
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
        :path="pathFor(placed.card.fileId)"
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
    <GcEmptyState v-else-if="diffFor(placed.card.fileId) !== null" icon="fileDiff" :line="nodeCopy.diffEmpty" />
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
          <div class="review-constellation-steps" data-review-canvas-pill>
            <GcButton size="roundIcon" variant="roundSurface" :aria-label="copy.previousStep"
              :disabled="currentStepId === null || stepDisabled(currentStepId, -1)" @click="previousStep">
              <GcIcon name="chevronLeft" size="tiny" />
            </GcButton>
            <p class="review-constellation-step" :aria-label="positionLabel">{{ stepCounter }}</p>
            <GcButton size="roundIcon" variant="roundSurface" :aria-label="copy.nextStep"
              :disabled="currentStepId === null || stepDisabled(currentStepId, 1)" @click="nextStep">
              <GcIcon name="chevronRight" size="tiny" />
            </GcButton>
          </div>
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
  display: grid;
  width: 100%;
  height: 100%;
  min-height: 0;
  grid-template-columns: minmax(0, 1fr) auto;
  grid-template-rows: minmax(0, 1fr);
}
.review-constellation.has-rail { grid-template-columns: var(--gc-review-rail-width) minmax(0, 1fr) auto; }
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
  overflow: clip;
  background: var(--gc-review-canvas-bg);
  background-image:
    radial-gradient(var(--gc-review-canvas-grid) var(--gc-size-1), transparent var(--gc-size-1));
  background-size: var(--gc-review-canvas-grid-size) var(--gc-review-canvas-grid-size);
  touch-action: none;
}
.review-canvas-stage { position: absolute; top: 0; left: 0; transform-origin: 0 0; z-index: 0; }
.review-canvas-stage.panning { cursor: grabbing; }
.review-canvas-overlay {
  position: absolute;
  inset: 0;
  z-index: 5;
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
.review-constellation-empty progress { width: 100%; accent-color: var(--gc-ac); }
.review-constellation-steps {
  position: absolute;
  bottom: var(--gc-size-10);
  left: var(--gc-size-10);
  display: flex;
  align-items: center;
  gap: var(--gc-size-6);
  pointer-events: auto;
}
.review-constellation-step {
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius);
  background: var(--gc-review-overlay-bg);
  padding: var(--gc-size-2) var(--gc-size-8);
  color: var(--gc-tx2);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11_5);
  font-variant-numeric: tabular-nums;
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
  z-index: 1;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  transition: left var(--gc-review-motion-pan) ease-out, top var(--gc-review-motion-pan) ease-out;
}
.review-constellation-node:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-constellation-node.current { z-index: 2; }
.review-constellation-node.current .review-canvas-tile { outline: var(--gc-size-2) solid var(--gc-ac); background: var(--gc-acbg); }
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
  align-items: flex-start;
  width: 100%;
  height: 100%;
  overflow: hidden;
  border: 0;
  border-radius: 0;
  background: transparent;
  padding: var(--gc-size-8);
  color: var(--gc-tx);
  text-align: left;
  cursor: pointer;
}
.review-canvas-tile-expand { position: absolute; top: var(--gc-size-4); right: var(--gc-size-4); z-index: 2; transform-origin: top right; }
.review-canvas-tile-copy { display: grid; min-width: 0; width: 100%; gap: var(--gc-size-2); line-height: var(--gc-line-identity); }
.review-canvas-tile-name { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.review-canvas-tile-directory { display: block; overflow: hidden; color: var(--gc-tx3); text-overflow: ellipsis; white-space: nowrap; direction: rtl; text-align: left; }
.review-canvas-tile-summary { display: -webkit-box; overflow: hidden; font-weight: 400; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow-wrap: anywhere; }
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
  display: flex;
  overflow: hidden;
  color: var(--gc-tx2);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11);
  white-space: nowrap;
}
.review-constellation-file-name { flex: none; max-width: 100%; overflow: hidden; color: var(--gc-tx); text-overflow: ellipsis; direction: rtl; text-align: left; }
.review-constellation-file-directory { min-width: 0; overflow: hidden; color: var(--gc-tx3); text-overflow: ellipsis; direction: rtl; text-align: left; }
.review-constellation-file-summary { display: -webkit-box; overflow: hidden; color: var(--gc-tx2); font-size: var(--gc-size-11); -webkit-box-orient: vertical; -webkit-line-clamp: 2; }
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
  .review-constellation, .review-constellation.has-rail { grid-template-columns: minmax(0, 1fr); }
  .review-rail { display: none; }
  .review-detail-column { position: absolute; inset: 0; z-index: 4; }
}
.review-stack-label {
  position: absolute; transform: translateY(-100%); padding-top: var(--gc-size-8); overflow: hidden;
  border-top: var(--gc-size-1) solid var(--gc-bd);
  color: var(--gc-tx2); font-size: var(--gc-size-11); text-overflow: ellipsis; white-space: nowrap;
}
.review-stack-label.source { border-top: 0; padding-bottom: var(--gc-size-8); }
.review-edge-label { fill: var(--gc-tx2); font-size: var(--gc-size-10); text-anchor: middle; paint-order: stroke; stroke: var(--gc-review-canvas-bg); stroke-width: var(--gc-size-4); stroke-linejoin: round; }
</style>
