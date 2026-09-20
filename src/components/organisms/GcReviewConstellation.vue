<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcSkeleton from '@/components/atoms/GcSkeleton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcReviewCanvasCard from '@/components/molecules/GcReviewCanvasCard.vue'
import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import GcReviewStackRail from '@/components/molecules/GcReviewStackRail.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import { useReviewConstellationLayout } from '@/composables/useReviewConstellationLayout'
import { useReviewDensity } from '@/composables/useReviewDensity'
import type { ReviewCanvasCard, ReviewCanvasNode } from '@/composables/useReviewConstellationLayout'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_ANALYSIS_ICONS,
  REVIEW_CANVAS_WINDOW_MARGIN_PX,
  REVIEW_CANVAS_WINDOW_THRESHOLD,
  REVIEW_CONSTELLATION_COPY as copy,
  REVIEW_DENSITY_OPTIONS,
  REVIEW_RECOVERY_COPY,
} from '@/constants/reviewAnalysis'
import type {
  ReviewAnalysis,
  ReviewAnchor,
  ReviewDensity,
  ReviewNodeId,
  ReviewSection,
  ReviewStack,
  SetReviewDensityRequest,
  SetReviewNodeExpandedRequest,
} from '@/types/generated/bindings'

interface PlacedCard {
  node: ReviewCanvasNode
  card: ReviewCanvasCard
}

const props = withDefaults(defineProps<{
  analysis: ReviewAnalysis | null
  density: ReviewDensity
  expandedNodes?: readonly ReviewNodeId[]
  selectedStackId?: string | null
  loading?: boolean
  analyzing?: boolean
  error?: string | null
  canRecover?: boolean
  recovering?: boolean
}>(), {
  expandedNodes: () => [],
  selectedStackId: null,
  loading: false,
  analyzing: false,
  error: null,
  canRecover: false,
  recovering: false,
})

const emit = defineEmits<{
  selectAnchor: [anchor: ReviewAnchor]
  setDensity: [request: SetReviewDensityRequest]
  setNodeExpanded: [request: SetReviewNodeExpandedRequest]
  selectStack: [stack: ReviewStack]
  analyze: []
  recover: []
}>()

const view = useReviewDensity(() => props.analysis, () => props.density, () => props.expandedNodes)
const { constellation, layout } = useReviewConstellationLayout(
  () => props.analysis,
  () => view.visibleFiles.value,
  () => view.visibleSections.value,
  () => view.foldGroups.value,
  () => props.selectedStackId,
)

const canvas = ref<HTMLElement | null>(null)
const viewport = ref({ top: 0, left: 0, width: 0, height: 0 })
const stepIndex = ref(0)
const announcement = ref('')
const sourceFileIds = ref<readonly string[]>([])

const steps = computed(() => constellation.value.steps)
const stepTotal = computed(() => steps.value.length)
const stepNumber = computed(() => (stepTotal.value === 0 ? 0 : Math.min(stepIndex.value + 1, stepTotal.value)))
const stepCounter = computed(() => copy.stepCounter(stepNumber.value, stepTotal.value))
const busy = computed(() => props.loading || props.analyzing)
const currentStepId = computed<string | null>(() => steps.value[stepIndex.value] ?? null)
const actionLabel = computed(() => {
  if (props.canRecover) return props.recovering ? REVIEW_RECOVERY_COPY.syncing : REVIEW_RECOVERY_COPY.syncAndRetry
  if (props.error !== null) return REVIEW_ANALYSIS_COPY.retry
  return props.analysis === null ? REVIEW_ANALYSIS_COPY.analyze : REVIEW_ANALYSIS_COPY.reanalyze
})
const actionDisabled = computed(() => busy.value || props.recovering)
const emptyLine = computed(() => props.analysis === null ? REVIEW_ANALYSIS_COPY.noPlanTitle : copy.noSteps)
const emptyDetail = computed(() => props.analysis === null ? REVIEW_ANALYSIS_COPY.noPlanBody : undefined)

function primaryAction(): void {
  if (props.canRecover) emit('recover')
  else emit('analyze')
}

const sectionByStep = computed(() => {
  const sections = new Map<string, ReviewSection>()
  for (const step of steps.value) {
    const card = constellation.value.cards.get(step)
    if (card !== undefined && card.kind === 'section') sections.set(step, card.section)
  }
  return sections
})

const fileStartIndexes = computed<readonly number[]>(() => {
  const starts: number[] = []
  let previous: string | null = null
  steps.value.forEach((step, index) => {
    const card = constellation.value.cards.get(step)
    const fileId = card !== undefined && card.kind === 'section' ? card.fileId : null
    if (fileId !== previous) starts.push(index)
    previous = fileId
  })
  return starts
})

const currentFileStart = computed(() => {
  let current = 0
  for (const start of fileStartIndexes.value) if (start <= stepIndex.value) current = start
  return current
})

const atFirstStep = computed(() => stepTotal.value === 0 || stepIndex.value <= 0)
const atLastStep = computed(() => stepTotal.value === 0 || stepIndex.value >= stepTotal.value - 1)
const atFirstFile = computed(() => !fileStartIndexes.value.some((start) => start < currentFileStart.value))
const atLastFile = computed(() => !fileStartIndexes.value.some((start) => start > currentFileStart.value))

const windowed = computed(() => layout.value.nodes.length > REVIEW_CANVAS_WINDOW_THRESHOLD)

const visibleNodes = computed<readonly ReviewCanvasNode[]>(() => {
  if (!windowed.value || viewport.value.height === 0) return layout.value.nodes
  const top = viewport.value.top - REVIEW_CANVAS_WINDOW_MARGIN_PX
  const bottom = viewport.value.top + viewport.value.height + REVIEW_CANVAS_WINDOW_MARGIN_PX
  const left = viewport.value.left - REVIEW_CANVAS_WINDOW_MARGIN_PX
  const right = viewport.value.left + viewport.value.width + REVIEW_CANVAS_WINDOW_MARGIN_PX
  return layout.value.nodes.filter((node) => node.y + node.height >= top && node.y <= bottom
    && node.x + node.width >= left && node.x <= right)
})

const placedCards = computed<readonly PlacedCard[]>(() => {
  const placed: PlacedCard[] = []
  for (const node of visibleNodes.value) {
    const card = constellation.value.cards.get(node.id)
    if (card !== undefined) placed.push({ node, card })
  }
  return placed
})

function nodeStyle(node: ReviewCanvasNode): Record<string, string> {
  return { left: `${node.x}px`, top: `${node.y}px`, width: `${node.width}px`, height: `${node.height}px` }
}

function anchorOf(section: ReviewSection): ReviewAnchor | null {
  return section.changedLineRanges[0] ?? null
}

function goToStep(index: number): void {
  if (stepTotal.value === 0) return
  const clamped = Math.min(Math.max(index, 0), stepTotal.value - 1)
  stepIndex.value = clamped
  const id = steps.value[clamped]
  if (id === undefined) return
  const section = sectionByStep.value.get(id)
  if (section === undefined) return
  const anchor = anchorOf(section)
  if (anchor !== null) emit('selectAnchor', anchor)
  announcement.value = copy.movedTo(section.title, clamped + 1, stepTotal.value)
  void nextTick(() => {
    canvas.value
      ?.querySelector(`[data-review-canvas-node="${CSS.escape(id)}"]`)
      ?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' })
  })
}

function nextStep(): void { goToStep(stepIndex.value + 1) }
function previousStep(): void { goToStep(stepIndex.value - 1) }

function nextFile(): void {
  const next = fileStartIndexes.value.find((start) => start > currentFileStart.value)
  if (next !== undefined) goToStep(next)
}

function previousFile(): void {
  let previous: number | null = null
  for (const start of fileStartIndexes.value) if (start < currentFileStart.value) previous = start
  if (previous !== null) goToStep(previous)
}

function activateSection(section: ReviewSection): void {
  const index = steps.value.findIndex((step) => sectionByStep.value.get(step)?.id === section.id)
  if (index >= 0) goToStep(index)
}

function unfold(group: ReviewFoldGroup): void {
  const scope = props.analysis?.scope
  if (scope === undefined) return
  for (const nodeId of group.nodeIds) emit('setNodeExpanded', { scope, nodeId, expanded: true })
}

function chooseDensity(density: ReviewDensity): void {
  const scope = props.analysis?.scope
  if (scope === undefined || density === props.density) return
  emit('setDensity', { providerAccountId: scope.providerAccountId, density })
}

function isSourceView(fileId: string): boolean {
  return sourceFileIds.value.includes(fileId)
}

function showSource(fileId: string): void {
  if (!isSourceView(fileId)) sourceFileIds.value = [...sourceFileIds.value, fileId]
  const first = (view.visibleSections.value.get(fileId) ?? [])[0]
  if (first === undefined) return
  const anchor = anchorOf(first)
  if (anchor !== null) emit('selectAnchor', anchor)
}

function showTree(fileId: string): void {
  sourceFileIds.value = sourceFileIds.value.filter((candidate) => candidate !== fileId)
}

function onScroll(event: Event): void {
  const element = event.target
  if (!(element instanceof HTMLElement)) return
  viewport.value = {
    top: element.scrollTop,
    left: element.scrollLeft,
    width: element.clientWidth,
    height: element.clientHeight,
  }
}

watch(() => [props.analysis?.scope.headOid, props.selectedStackId, props.density], () => {
  stepIndex.value = 0
  announcement.value = ''
})

defineExpose({ nextStep, previousStep, nextFile, previousFile })
</script>

<template>
  <section class="review-constellation" :aria-label="copy.canvas">
    <div class="review-constellation-toolbar" role="group" :aria-label="copy.toolbar">
      <GcReviewStackRail
        v-if="analysis"
        class="review-constellation-rail"
        :analysis="analysis"
        :selected-stack-id="selectedStackId"
        @select="emit('selectStack', $event)"
      />
      <div class="review-constellation-controls">
        <p class="review-constellation-step" :aria-label="copy.stepLabel">{{ stepCounter }}</p>
        <GcSettingsSegmented
          :label="REVIEW_ANALYSIS_COPY.density"
          :model-value="density"
          :options="REVIEW_DENSITY_OPTIONS"
          :disabled="analysis === null"
          @update:model-value="chooseDensity"
        />
      </div>
    </div>
    <div v-if="error" class="review-constellation-error" role="alert">
      <p class="review-constellation-error-message">{{ error }}</p>
      <GcButton variant="primary" :disabled="actionDisabled" @click="primaryAction">{{ actionLabel }}</GcButton>
    </div>
    <div v-if="busy" class="review-constellation-busy" role="status">
      <GcSkeleton :lines="4" />
    </div>
    <div v-else-if="layout.nodes.length === 0" class="review-constellation-empty">
      <GcEmptyState :icon="REVIEW_ANALYSIS_ICONS.noPlan" :line="emptyLine" :detail="emptyDetail" />
      <GcButton v-if="!error" variant="ghost" :disabled="actionDisabled" @click="primaryAction">{{ actionLabel }}</GcButton>
    </div>
    <div v-else class="review-constellation-stage">
      <div ref="canvas" class="review-constellation-canvas" @scroll="onScroll">
        <div
          class="review-constellation-surface"
          :style="{ width: `${layout.width}px`, height: `${layout.height}px` }"
        >
          <svg
            class="review-constellation-edges"
            :width="layout.width"
            :height="layout.height"
            aria-hidden="true"
          >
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
            <path
              v-for="edge in layout.edges"
              :key="edge.id"
              class="review-constellation-edge"
              :d="edge.path"
              marker-end="url(#review-constellation-arrow)"
            />
          </svg>
          <div
            v-for="placed in placedCards"
            :key="placed.node.id"
            class="review-constellation-node"
            :data-review-canvas-node="placed.node.id"
            :style="nodeStyle(placed.node)"
          >
            <div
              v-if="placed.card.kind === 'file'"
              class="review-constellation-file"
              :data-review-canvas-file="placed.card.file.id"
            >
              <span class="review-constellation-path">{{ placed.card.file.path }}</span>
              <div class="review-constellation-view" role="group" :aria-label="copy.viewToggle(placed.card.file.path)">
                <button
                  type="button"
                  :aria-pressed="!isSourceView(placed.card.file.id)"
                  @click="showTree(placed.card.file.id)"
                >{{ copy.treeView }}</button>
                <button
                  type="button"
                  :aria-pressed="isSourceView(placed.card.file.id)"
                  @click="showSource(placed.card.file.id)"
                >{{ copy.sourceView }}</button>
              </div>
            </div>
            <GcReviewCanvasCard
              v-else-if="placed.card.kind === 'section'"
              :section="placed.card.section"
              :path="placed.card.fileId"
              :active="placed.node.id === currentStepId"
              :current="placed.node.id === currentStepId"
              @activate="activateSection"
            />
            <GcReviewFoldCard
              v-else
              :group="placed.card.group"
              :preview-title="placed.card.previewTitle"
              @unfold="unfold"
            />
          </div>
        </div>
      </div>
      <div class="review-constellation-pager review-constellation-pager--start">
        <GcButton
          data-review-constellation-control="previous-file"
          :disabled="atFirstFile"
          :title="atFirstFile ? copy.atFirstFile : copy.previousFile"
          :aria-label="copy.previousFile"
          @click="previousFile"
        >«</GcButton>
        <GcButton
          data-review-constellation-control="previous-step"
          :disabled="atFirstStep"
          :title="atFirstStep ? copy.atFirstStep : copy.previousStep"
          :aria-label="copy.previousStep"
          @click="previousStep"
        >‹</GcButton>
      </div>
      <div class="review-constellation-pager review-constellation-pager--end">
        <GcButton
          data-review-constellation-control="next-step"
          :disabled="atLastStep"
          :title="atLastStep ? copy.atLastStep : copy.nextStep"
          :aria-label="copy.nextStep"
          @click="nextStep"
        >›</GcButton>
        <GcButton
          data-review-constellation-control="next-file"
          :disabled="atLastFile"
          :title="atLastFile ? copy.atLastFile : copy.nextFile"
          :aria-label="copy.nextFile"
          @click="nextFile"
        >»</GcButton>
      </div>
      <p class="review-constellation-announcement" aria-live="polite">{{ announcement }}</p>
    </div>
  </section>
</template>

<style scoped>
.review-constellation {
  display: flex;
  flex: 1;
  min-width: 0;
  min-height: 0;
  flex-direction: column;
  overflow: hidden;
}
.review-constellation-toolbar {
  display: flex;
  flex: none;
  align-items: center;
  gap: var(--gc-size-12);
  border-bottom: var(--gc-size-1) solid var(--gc-bd);
  padding: var(--gc-size-8) var(--gc-size-16);
}
.review-constellation-rail { flex: 1; min-width: 0; max-width: var(--gc-review-rail-width); }
.review-constellation-controls { display: flex; align-items: center; gap: var(--gc-size-12); margin-left: auto; }
.review-constellation-step {
  color: var(--gc-tx3);
  font-family: var(--gc-font-mono);
  font-size: var(--gc-size-11_5);
  font-variant-numeric: tabular-nums;
}
.review-constellation-error {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--gc-size-12);
  border-bottom: var(--gc-size-1) solid var(--gc-bd2);
  border-left: var(--gc-size-2) solid var(--gc-red);
  background: var(--gc-elev);
  padding: var(--gc-size-10) var(--gc-size-12);
  color: var(--gc-red);
  font-size: var(--gc-size-11);
  line-height: var(--gc-line-body);
}
.review-constellation-error-message { flex: 1; min-width: 0; }
.review-constellation-busy { padding: var(--gc-size-24); }
.review-constellation-empty {
  display: flex;
  flex: 1;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--gc-size-12);
  padding: var(--gc-size-24);
  color: var(--gc-tx3);
  font-size: var(--gc-size-12_5);
  text-align: center;
}
.review-constellation-stage { position: relative; display: flex; flex: 1; min-width: 0; min-height: 0; }
.review-constellation-canvas { flex: 1; min-width: 0; min-height: 0; overflow: auto; }
.review-constellation-surface { position: relative; }
.review-constellation-edges { position: absolute; inset: 0; pointer-events: none; }
.review-constellation-edge {
  fill: none;
  stroke: var(--gc-review-edge-active);
  stroke-width: var(--gc-size-1_5);
  opacity: 0.55;
}
.review-constellation-arrow path { fill: var(--gc-review-edge-active); stroke: none; opacity: 0.55; }
.review-constellation-node { position: absolute; }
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
  color: var(--gc-tx3);
  font-size: var(--gc-size-10_5);
}
.review-constellation-view button[aria-pressed='true'] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.review-constellation-view button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-constellation-pager {
  position: absolute;
  top: 50%;
  display: grid;
  gap: var(--gc-size-6);
  transform: translateY(-50%);
}
.review-constellation-pager--start { left: var(--gc-size-8); }
.review-constellation-pager--end { right: var(--gc-size-8); }
.review-constellation-announcement {
  position: absolute;
  width: var(--gc-size-1);
  height: var(--gc-size-1);
  overflow: hidden;
  clip: rect(0 0 0 0);
  white-space: nowrap;
}
</style>
