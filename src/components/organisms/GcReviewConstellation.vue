<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcReviewCanvasCard from '@/components/molecules/GcReviewCanvasCard.vue'
import GcReviewCanvasMinimap from '@/components/molecules/GcReviewCanvasMinimap.vue'
import GcReviewCommentableDiff from '@/components/molecules/GcReviewCommentableDiff.vue'
import GcReviewDensityControl from '@/components/molecules/GcReviewDensityControl.vue'
import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import GcReviewStackRail from '@/components/molecules/GcReviewStackRail.vue'
import { reviewCanvasRectIntersects, useReviewCanvasViewport } from '@/composables/useReviewCanvasViewport'
import { buildReviewConstellation, computeReviewCanvasLayout, computeReviewSourceLayout, reviewSelectionFallback } from '@/composables/useReviewConstellationLayout'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import type { ReviewAnalysisRecovery, ReviewPageRecovery } from '@/stores/reviewAnalysis'
import { REVIEW_CONSTELLATION_DESIGN_COPY as designCopy } from '@/constants/reviewConstellation'
import { useReviewDensity } from '@/composables/useReviewDensity'
import type {
  ReviewCanvasCard,
  ReviewCanvasMinimapNode,
  ReviewCanvasNode,
  ReviewCanvasNodeSize,
  ReviewCanvasRelationEdge,
} from '@/composables/useReviewConstellationLayout'
import type { ReviewCanvasRect } from '@/composables/useReviewCanvasViewport'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_ANALYSIS_ICONS,
  REVIEW_REPOSITORY_PHASE_COPY,
  REVIEW_RECOVERY_COPY,
  REVIEW_CANVAS_ARIA,
  REVIEW_CANVAS_ICONS,
  REVIEW_CANVAS_NODE_COPY as nodeCopy,
  REVIEW_CONSTELLATION_COPY as copy,
  REVIEW_NODE_EXPANSION_BATCH_LIMIT,
  REVIEW_PROGRESS_MAX,
  reviewProgressFraction,
  reviewProgressTaskDetail,
} from '@/constants/reviewAnalysis'
import {
  REVIEW_CANVAS_ARROW_GAP_PX,
  REVIEW_CANVAS_CULL_MARGIN_PX,
  REVIEW_CANVAS_CARD_HEIGHT_BY_DENSITY,
  REVIEW_CANVAS_CARD_PREVIEW_LINES,
  REVIEW_CANVAS_CARD_WIDTH_BY_DENSITY,
  REVIEW_CANVAS_EDGE_DETAIL_ZOOM,
  REVIEW_CANVAS_EDGE_BOUNDS_MIN_PX,
  REVIEW_CANVAS_EDGE_LABEL_MAX_CHARS,
  REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX,
  REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX,
  REVIEW_CANVAS_MAX_RENDERED_NODES,
  REVIEW_CANVAS_MAX_RENDERED_EDGES,
  REVIEW_CANVAS_MAX_RENDERED_RELATION_EDGES,
  REVIEW_CANVAS_MINIMAP,
  REVIEW_CANVAS_RELATION_EDGE_DASH,
  REVIEW_CANVAS_RELATION_EDGE_OPACITY_VAR,
  REVIEW_CANVAS_SIMPLIFY_ZOOM,
  REVIEW_CANVAS_TILE_FONT_PX,
  REVIEW_CANVAS_TILE_LABEL_MIN_WIDTH_PX,
  REVIEW_CANVAS_TILE_LABEL_MIN_HEIGHT_PX,
  REVIEW_CANVAS_WINDOW_THRESHOLD,
  REVIEW_CANVAS_ZOOM_STEP,
  REVIEW_CARD_LONG_DIFF_LINE_THRESHOLD,
  reviewRelationKindOpacity,
} from '@/constants/reviewCanvas'
import { REVIEW_SHORTCUT_KEYS } from '@/constants/reviewShortcuts'
import type { ReviewFileDiffState } from '@/stores/reviewAnalysis'
import type {
  DiffFile,
  ProviderReviewComment,
  ReviewRepositoryPhase,
  ReviewRepositoryProgress,
  ReviewAnalysis,
  ReviewAnalysisManifest,
  ReviewAnchor,
  ReviewDensity,
  ReviewNodeId,
  ReviewSection,
  ReviewFile,
  ReviewStack,
  SetReviewDensityRequest,
  SetReviewNodeExpandedRequest,
  SetReviewNodesExpandedRequest,
} from '@/types/generated/bindings'

interface PlacedCard {
  node: ReviewCanvasNode
  card: ReviewCanvasCard
}

interface ReviewDetailOpenRequest {
  trigger: HTMLElement
  origin: { left: number; top: number; width: number; height: number }
  diff: DiffFile
  anchor: ReviewAnchor | null
}

const ESCAPE_KEY = 'Escape'

const props = withDefaults(defineProps<{
  analysis: ReviewAnalysis | null
  manifest?: ReviewAnalysisManifest | null
  pageErrors?: Readonly<Record<number, string>>
  pageLoading?: Readonly<Record<number, boolean>>
  pageRecoveries?: Readonly<Record<number, ReviewPageRecovery>>
  density: ReviewDensity
  densityBusy?: boolean
  expandedNodeKeysByStackId?: ReadonlyMap<string, ReadonlySet<string>>
  selectedStackId?: string | null
  loading?: boolean
  phase?: ReviewRepositoryPhase | null
  progress?: ReviewRepositoryProgress | null
  analyzing?: boolean
  error?: string | null
  recovery?: ReviewAnalysisRecovery | null
  canRecover?: boolean
  recovering?: boolean
  fileDiffs?: Readonly<Record<string, ReviewFileDiffState>>
  reviewTabId?: string | null
  baseOid?: string | null
  headOid?: string | null
  comments?: readonly ProviderReviewComment[]
  prAuthor?: string
  localAnalysisMode?: boolean
}>(), {
  expandedNodeKeysByStackId: () => new Map(),
  selectedStackId: null,
  densityBusy: false,
  loading: false,
  analyzing: false,
  phase: null,
  progress: null,
  error: null,
  recovery: null,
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

const emit = defineEmits<{
  dependencyDetails: [anchor: HTMLElement | null]
  openDetail: [request: ReviewDetailOpenRequest]
  selectAnchor: [anchor: ReviewAnchor]
  selectNode: [node: ReviewNodeId]
  requestFileDiffs: [fileIds: readonly string[]]
  setDensity: [request: SetReviewDensityRequest]
  setNodeExpanded: [request: SetReviewNodeExpandedRequest]
  setNodesExpanded: [request: SetReviewNodesExpandedRequest]
  selectStack: [stack: ReviewStack | null]
  analyze: []
  recover: []
  linkRepository: []
  requestOrdinal: [ordinal: number]
}>()

defineSlots<{ detail?(): unknown }>()

const expandedCardIds = ref<readonly string[]>([])
const selectedId = ref<string | null>(null)
const pendingNodeId = ref<string | null>(null)
const marks = useReviewMarksStore()
const announcement = ref('')
const layoutMode = ref<'tree' | 'source'>('tree')
const canvasRef = ref<HTMLElement | null>(null)
const hoveredNodeId = ref<string | null>(null)
const pendingStackFocus = ref(false)

const view = useReviewDensity(() => props.analysis, () => props.density, () => props.expandedNodeKeysByStackId)
const nodeSizes = computed<ReadonlyMap<string, ReviewCanvasNodeSize>>(() => {
  const sizes = new Map<string, ReviewCanvasNodeSize>()
  for (const file of props.analysis?.files ?? []) {
    for (const section of file.sectionTree?.sections ?? []) {
      sizes.set(`section:${file.id}:${section.id}`, {
        width: REVIEW_CANVAS_CARD_WIDTH_BY_DENSITY[props.density],
        height: REVIEW_CANVAS_CARD_HEIGHT_BY_DENSITY[props.density],
      })
    }
  }
  for (const id of expandedCardIds.value) {
    sizes.set(id, { width: REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX, height: REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX })
  }
  return sizes
})
const constellation = computed(() => buildReviewConstellation(
  props.analysis, view.visibleFiles.value, view.visibleSections.value,
  view.foldGroups.value, null, nodeSizes.value,
))
const fullConstellation = computed(() => buildReviewConstellation(
  props.analysis, props.analysis?.files ?? [],
  new Map((props.analysis?.files ?? []).map(file => [file.id, file.sectionTree?.sections ?? []])),
  [], null, nodeSizes.value,
))
const layout = computed(() => {
  const nodes = props.density === '0.1x' || props.selectedStackId === null
    ? constellation.value.nodes
    : constellation.value.nodes.filter(node => node.stackId === props.selectedStackId)
  return layoutMode.value === 'source'
    ? computeReviewSourceLayout(nodes)
    : computeReviewCanvasLayout(nodes, constellation.value.relations)
})
const viewport = useReviewCanvasViewport(() => ({ width: layout.value.width, height: layout.value.height }))

const steps = computed(() => constellation.value.steps)
const stepIndex = computed(() => Math.max(0, selectedId.value === null ? 0 : steps.value.indexOf(selectedId.value)))
const stepTotal = computed(() => steps.value.length)
const stepNumber = computed(() => (stepTotal.value === 0 ? 0 : Math.min(stepIndex.value + 1, stepTotal.value)))
const stepCounter = computed(() => copy.stepCounter(stepNumber.value, stepTotal.value))
const busy = computed(() => props.loading || props.analyzing)
const activePhase = computed(() => props.progress?.phase ?? props.phase)
const progressDetail = computed(() => reviewProgressTaskDetail(activePhase.value, props.progress, props.analyzing))
const progressFraction = computed(() => reviewProgressFraction(props.progress, activePhase.value))
const currentStepId = computed(() => selectedId.value)
const stacks = computed<readonly ReviewStack[]>(() => props.analysis?.stacks ?? [])
const stackNumber = computed(() => {
  const selectedStack = currentStepId.value === null ? null : stackForStep(currentStepId.value)
  const index = stacks.value.findIndex((stack) => stack.id === (selectedStack?.id ?? props.selectedStackId))
  return index >= 0 ? index + 1 : 0
})
const positionLabel = computed(() => REVIEW_CANVAS_ARIA.positionPill(
  stepNumber.value,
  stepTotal.value,
  stackNumber.value,
  stacks.value.length,
))
const zoomPercent = computed(() => Math.round(viewport.zoom.value * 100))
const simplified = computed(() => viewport.zoom.value < REVIEW_CANVAS_SIMPLIFY_ZOOM)
const detailedEdges = computed(() => viewport.zoom.value >= REVIEW_CANVAS_EDGE_DETAIL_ZOOM)

const actionLabel = computed(() => {
  if (props.recovery === 'linkLocalRepository') return REVIEW_ANALYSIS_COPY.linkLocalRepository
  if (props.canRecover) return props.recovering ? REVIEW_RECOVERY_COPY.syncing : REVIEW_RECOVERY_COPY.syncAndRetry
  return props.analysis === null ? REVIEW_ANALYSIS_COPY.analyze : REVIEW_ANALYSIS_COPY.reanalyze
})
const actionDisabled = computed(() => busy.value || props.recovering)
const emptyLine = computed(() => props.analysis === null
  ? (props.error === null || props.recovery === 'linkLocalRepository' ? REVIEW_ANALYSIS_COPY.noPlanTitle : REVIEW_ANALYSIS_COPY.unavailableTitle)
  : copy.noSteps)
const emptyDetail = computed(() => props.recovery === 'linkLocalRepository' ? props.error ?? undefined
  : props.analysis === null
  ? (props.error === null ? REVIEW_ANALYSIS_COPY.noPlanBody : REVIEW_ANALYSIS_COPY.unavailableBody)
  : undefined)

function primaryAction(): void {
  if (props.recovery === 'linkLocalRepository') emit('linkRepository')
  else if (props.canRecover) emit('recover')
  else emit('analyze')
}

const pathByFileId = computed(() => {
  const paths = new Map<string, string>()
  for (const file of props.analysis?.files ?? []) paths.set(file.id, file.path)
  return paths
})

const priorityByNodeId = computed(() => {
  const priorities = new Map<string, ReviewCanvasMinimapNode['priority']>()
  for (const [id, card] of constellation.value.cards) {
    if (card.kind === 'file') priorities.set(id, card.file.reviewPriority)
    else if (card.kind === 'section') priorities.set(id, card.section.reviewPriority)
    else priorities.set(id, card.group.reviewPriority)
  }
  return priorities
})

const nodePositions = computed(() => {
  const positions = new Map<string, number>()
  layout.value.nodes.forEach((node, index) => positions.set(node.id, index + 1))
  return positions
})

const windowed = computed(() => layout.value.nodes.length > REVIEW_CANVAS_WINDOW_THRESHOLD)
const measured = computed(() => viewport.visibleRect.value.width > 0 && viewport.visibleRect.value.height > 0)
const measurementInteractionRevision = ref(viewport.interactionRevision.value)

function nodeRect(node: ReviewCanvasNode): ReviewCanvasRect {
  return { left: node.x, top: node.y, width: node.width, height: node.height }
}

const visibleNodes = computed<readonly ReviewCanvasNode[]>(() => {
  if (!windowed.value) return layout.value.nodes
  if (!measured.value) return []
  const rect = viewport.visibleRect.value
  const culled: ReviewCanvasRect = {
    left: rect.left - REVIEW_CANVAS_CULL_MARGIN_PX,
    top: rect.top - REVIEW_CANVAS_CULL_MARGIN_PX,
    width: rect.width + REVIEW_CANVAS_CULL_MARGIN_PX * 2,
    height: rect.height + REVIEW_CANVAS_CULL_MARGIN_PX * 2,
  }
  const kept = layout.value.nodes.filter((node) => reviewCanvasRectIntersects(culled, nodeRect(node)))
  if (kept.length <= REVIEW_CANVAS_MAX_RENDERED_NODES) return kept
  const selected = kept.find((node) => node.id === currentStepId.value)
  const center = { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
  const nearest = [...kept].sort((left, right) => {
    const leftX = left.x + left.width / 2 - center.x
    const leftY = left.y + left.height / 2 - center.y
    const rightX = right.x + right.width / 2 - center.x
    const rightY = right.y + right.height / 2 - center.y
    return leftX * leftX + leftY * leftY - rightX * rightX - rightY * rightY
  }).slice(0, REVIEW_CANVAS_MAX_RENDERED_NODES)
  const prioritized = [selected, kept[0], ...nearest]
    .filter((node): node is ReviewCanvasNode => node !== undefined)
  return [...new Set(prioritized)].slice(0, REVIEW_CANVAS_MAX_RENDERED_NODES)
})

const placedCards = computed<readonly PlacedCard[]>(() => {
  const placed: PlacedCard[] = []
  for (const node of visibleNodes.value) {
    const card = constellation.value.cards.get(node.id)
    if (card !== undefined) placed.push({ node, card })
  }
  return placed
})

const previewFileIds = computed(() => props.density === '0.1x' ? [] : [...new Set(placedCards.value.flatMap(({ card }) =>
  card.kind === 'section' ? [card.fileId] : []))])
watch(() => ({ scope: props.analysis?.scope, fileIds: previewFileIds.value }), (current, previous) => {
  if (previous !== undefined && current.scope === previous.scope
    && current.fileIds.length === previous.fileIds.length
    && current.fileIds.every((id, index) => id === previous.fileIds[index])) return
  emit('requestFileDiffs', current.fileIds)
}, { immediate: true })

const visibleEdges = computed(() => {
  const rect = viewport.visibleRect.value
  const center = { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
  const nodes = new Map(layout.value.nodes.map((node) => [node.id, node]))
  const candidates = layout.value.edges.flatMap((edge, index) => {
    const parent = nodes.get(edge.parentId)
    const child = nodes.get(edge.childId)
    if (parent === undefined || child === undefined) return []
    const left = Math.min(parent.x + parent.width / 2, child.x + child.width / 2)
    const childEdgeY = child.y + child.height + REVIEW_CANVAS_ARROW_GAP_PX
    const top = Math.min(parent.y, childEdgeY)
    const bounds = {
      left,
      top,
      width: Math.max(REVIEW_CANVAS_EDGE_BOUNDS_MIN_PX, Math.abs(child.x + child.width / 2 - (parent.x + parent.width / 2))),
      height: Math.max(REVIEW_CANVAS_EDGE_BOUNDS_MIN_PX, Math.abs(parent.y - childEdgeY)),
    }
    if (!reviewCanvasRectIntersects(rect, bounds)) return []
    const distanceX = edge.labelX - center.x
    const distanceY = edge.labelY - center.y
    return [{ edge, index, distance: distanceX * distanceX + distanceY * distanceY }]
  })
  return candidates.sort((left, right) => left.distance - right.distance || left.index - right.index)
    .slice(0, REVIEW_CANVAS_MAX_RENDERED_EDGES).map(({ edge }) => edge)
})
const visibleRelationEdges = computed(() => {
  const onscreen = new Set(layout.value.nodes
    .filter((node) => reviewCanvasRectIntersects(viewport.visibleRect.value, nodeRect(node)))
    .map((node) => node.id))
  const nodes = new Map(layout.value.nodes.map((node) => [node.id, node]))
  const focus = nodes.get(focusedNodeId.value ?? '')
  if (focus === undefined) return []
  const focusX = focus.x + focus.width / 2
  const focusY = focus.y + focus.height / 2
  return layout.value.relationEdges.flatMap((edge, index) => {
    if (!activeRelationEdgeIds.value.has(edge.id)
      || (!onscreen.has(edge.fromId) && !onscreen.has(edge.toId))) return []
    const from = nodes.get(edge.fromId)
    const to = nodes.get(edge.toId)
    if (from === undefined || to === undefined) return []
    const midpointX = (from.x + from.width / 2 + to.x + to.width / 2) / 2
    const midpointY = (from.y + from.height / 2 + to.y + to.height / 2) / 2
    const distanceX = midpointX - focusX
    const distanceY = midpointY - focusY
    return [{ edge, index, distance: distanceX * distanceX + distanceY * distanceY }]
  }).sort((left, right) => left.distance - right.distance || left.index - right.index)
    .slice(0, REVIEW_CANVAS_MAX_RENDERED_RELATION_EDGES)
    .map(({ edge }) => edge)
})

const activeEdgeIds = computed(() => {
  const active = new Set<string>()
  const parents = new Map(layout.value.nodes.map((node) => [node.id, node.parentId]))
  let cursor = currentStepId.value
  while (cursor !== null) {
    const parentId = parents.get(cursor) ?? null
    if (parentId === null) break
    active.add(`${parentId}->${cursor}`)
    cursor = parentId
  }
  return active
})

const focusedNodeId = computed(() => hoveredNodeId.value ?? currentStepId.value)

const activeRelationEdgeIds = computed(() => {
  const focusId = focusedNodeId.value
  if (focusId === null) return new Set<string>()
  const active = new Set<string>()
  for (const edge of layout.value.relationEdges) {
    if (edge.fromId === focusId || edge.toId === focusId) active.add(edge.id)
  }
  return active
})

function setHoveredNode(nodeId: string | null): void {
  hoveredNodeId.value = nodeId
}

function relationEdgeStyle(edge: ReviewCanvasRelationEdge): Record<string, string> {
  return {
    strokeDasharray: REVIEW_CANVAS_RELATION_EDGE_DASH[edge.kind],
    [REVIEW_CANVAS_RELATION_EDGE_OPACITY_VAR]: String(reviewRelationKindOpacity(edge.kind)),
  }
}

const minimapNodes = computed<readonly ReviewCanvasMinimapNode[]>(() => layout.value.nodes.map((node) => ({
  id: node.id,
  x: node.x,
  y: node.y,
  width: node.width,
  height: node.height,
  priority: priorityByNodeId.value.get(node.id) ?? 'skim',
})))
const overviewPaths = computed(() => {
  if (!simplified.value) return []
  const paths = new Map<string, string[]>()
  for (const node of layout.value.nodes) {
    const priority = priorityByNodeId.value.get(node.id)
    if (priority === undefined) throw new RangeError(node.id)
    const segments = paths.get(priority) ?? []
    segments.push(`M ${node.x} ${node.y} h ${node.width} v ${node.height} h ${-node.width} Z`)
    paths.set(priority, segments)
  }
  return [...paths].map(([priority, segments]) => ({ priority, path: segments.join(' ') }))
})

function tileLabelVisible(node: ReviewCanvasNode): boolean {
  return node.width * viewport.zoom.value >= REVIEW_CANVAS_TILE_LABEL_MIN_WIDTH_PX
    && node.height * viewport.zoom.value >= REVIEW_CANVAS_TILE_LABEL_MIN_HEIGHT_PX
}

const tileLabelStyle = computed(() => ({ fontSize: `${REVIEW_CANVAS_TILE_FONT_PX / viewport.zoom.value}px` }))

const minimapVisible = computed(() => layout.value.nodes.length >= REVIEW_CANVAS_MINIMAP.minNodes)

const panStyle = computed(() => {
  const ratio = window.devicePixelRatio || 1
  const x = Math.round(viewport.offset.value.x * ratio) / ratio
  const y = Math.round(viewport.offset.value.y * ratio) / ratio
  return { transform: `translate(${x}px, ${y}px)` }
})
const stageStyle = computed(() => ({
  width: `${layout.value.width}px`,
  height: `${layout.value.height}px`,
  zoom: `${viewport.zoom.value}`,
}))

function compactTitle(card: ReviewCanvasCard): string {
  if (card.kind === 'file') return card.file.path
  if (card.kind === 'section') return card.section.title
  return copy.foldPreview(card.previewTitle ?? copy.noSteps)
}

function activateCompactCard(card: ReviewCanvasCard): void {
  if (card.kind === 'fold') {
    unfold(card.group)
    return
  }
  viewport.setZoom(1)
  goToStep(steps.value.indexOf(card.id))
  focusNode(card.id, true)
}

function nodeStyle(node: ReviewCanvasNode): Record<string, string> {
  return { left: `${node.x}px`, top: `${node.y}px`, width: `${node.width}px`, height: `${node.height}px` }
}

function anchorOf(section: ReviewSection): ReviewAnchor | null {
  return section.changedLineRanges[0] ?? null
}

function isExpanded(nodeId: string): boolean {
  return expandedCardIds.value.includes(nodeId)
}

function diffFor(fileId: string): DiffFile | null {
  return props.fileDiffs[fileId]?.diff ?? null
}

function hasLongDiff(diff: DiffFile | null): boolean {
  return (diff?.hunks.reduce((total, hunk) => total + hunk.lines.length, 0) ?? 0) > REVIEW_CARD_LONG_DIFF_LINE_THRESHOLD
}

function emitDetailOpen(trigger: HTMLElement, nodeId: string, section: ReviewSection, diff: DiffFile | null): void {
  if (diff === null) return
  goToStep(steps.value.indexOf(nodeId))
  const node = trigger.closest<HTMLElement>('[data-review-canvas-node]') ?? trigger
  const bounds = node.getBoundingClientRect()
  emit('openDetail', {
    trigger,
    origin: { left: bounds.left, top: bounds.top, width: bounds.width, height: bounds.height },
    diff,
    anchor: anchorOf(section),
  })
}

function openDetailFromCanvasTrigger(trigger: HTMLElement, nodeId: string, section: ReviewSection, diff: DiffFile | null): void {
  emitDetailOpen(trigger, nodeId, section, diff)
}

function focusNode(id: string, force = true, defer = true): void {
  const focus = (): void => {
    if (!measured.value) return
    const node = layout.value.nodes.find((candidate) => candidate.id === id)
    if (node !== undefined) viewport.centerOn(nodeRect(node), true, force)
  }
  if (defer) void nextTick(focus)
  else focus()
}

function firstStepForStack(stack: ReviewStack | null): string | null {
  return steps.value.find((id) => {
    const card = constellation.value.cards.get(id)
    if (card === undefined || card.kind === 'fold') return false
    const fileId = card.kind === 'section' ? card.fileId : card.file.id
    return stack === null || stack.fileIds.includes(fileId)
  }) ?? null
}

function focusStack(stack: ReviewStack | null): void {
  const id = firstStepForStack(stack)
  if (id === null) {
    const fileId = stack?.fileIds[0]
    if (fileId !== undefined) selectNode({ kind: 'file', fileId })
    return
  }
  viewport.setZoom(1)
  goToStep(steps.value.indexOf(id))
}

function goToStep(index: number): void {
  if (stepTotal.value === 0) return
  const clamped = Math.min(Math.max(index, 0), stepTotal.value - 1)
  selectedId.value = steps.value[clamped] ?? null
  const id = steps.value[clamped]
  if (id === undefined) return
  const card = constellation.value.cards.get(id)
  if (card === undefined || card.kind === 'fold') return
  if (card.kind === 'section') {
    emit('selectNode', { kind: 'section', fileId: card.fileId, sectionId: card.section.id })
    const anchor = anchorOf(card.section)
    if (anchor !== null) emit('selectAnchor', anchor)
  } else emit('selectNode', { kind: 'file', fileId: card.file.id })
  const stack = stackForStep(id)
  if (props.selectedStackId !== null && stack !== null && props.selectedStackId !== stack.id) emit('selectStack', stack)
  announcement.value = copy.movedTo(card.kind === 'section' ? card.section.title : card.file.path, clamped + 1, stepTotal.value)
  const restoreDetail = simplified.value && props.density !== '0.1x'
  if (restoreDetail) viewport.setZoom(1)
  focusNode(id, true)
}

function stackForStep(id: string): ReviewStack | null {
  const node = constellation.value.nodes.find((candidate) => candidate.id === id)
  return stacks.value.find((stack) => stack.id === node?.stackId) ?? null
}

function adjacentStackOrdinal(direction: number): number {
  const currentStackId = props.selectedStackId ?? (currentStepId.value === null ? null : stackForStep(currentStepId.value)?.id)
  const ids = props.manifest?.stackIds ?? stacks.value.map(stack => stack.id)
  return ids.indexOf(currentStackId ?? '') + direction
}

function stepFrom(nodeId: string, direction: number): void {
  const index = steps.value.indexOf(nodeId)
  if (index < 0) return
  if (index + direction >= 0 && index + direction < steps.value.length) goToStep(index + direction)
  else {
    const ordinal = adjacentStackOrdinal(direction)
    if (ordinal >= 0 && ordinal < (props.manifest?.stackIds.length ?? stacks.value.length)) emit('requestOrdinal', ordinal)
  }
}

function stepDisabled(nodeId: string, direction: number): boolean {
  const index = steps.value.indexOf(nodeId) + direction
  return (index < 0 || index >= steps.value.length)
    && (adjacentStackOrdinal(direction) < 0 || adjacentStackOrdinal(direction) >= (props.manifest?.stackIds.length ?? stacks.value.length))
}

const fileStartIndexes = computed<readonly number[]>(() => {
  const starts: number[] = []
  let currentFileId: string | null = null
  steps.value.forEach((step, index) => {
    const card = constellation.value.cards.get(step)
    if (card === undefined || card.kind === 'fold') return
    const fileId = card.kind === 'section' ? card.fileId : card.file.id
    if (fileId !== currentFileId) {
      currentFileId = fileId
      starts.push(index)
    }
  })
  return starts
})

function nextStep(): void {
  const id = currentStepId.value
  if (id === null) return
  stepFrom(id, 1)
}

function previousStep(): void {
  const id = currentStepId.value
  if (id === null) return
  stepFrom(id, -1)
}

function nextFile(): void {
  const next = fileStartIndexes.value.find((start) => start > stepIndex.value)
  if (next === undefined) {
    announcement.value = copy.atLastFile
    return
  }
  goToFileStep(next)
}

function goToFileStep(index: number): void {
  goToStep(index)
}

function previousFile(): void {
  const starts = fileStartIndexes.value
  const currentStart = [...starts].reverse().find((start) => start <= stepIndex.value) ?? 0
  const previous = [...starts].reverse().find((start) => start < currentStart)
  if (previous === undefined) {
    announcement.value = copy.atFirstFile
    return
  }
  goToFileStep(previous)
}

function toggleExpanded(nodeId: string): void {
  if (isExpanded(nodeId)) {
    expandedCardIds.value = expandedCardIds.value.filter((candidate) => candidate !== nodeId)
    return
  }
  expandedCardIds.value = [...expandedCardIds.value, nodeId]
  const index = steps.value.indexOf(nodeId)
  if (index >= 0) goToStep(index)
}

function onNodeKeydown(nodeId: string, event: KeyboardEvent): void {
  if (REVIEW_SHORTCUT_KEYS.toggleExpandNode.includes(event.key)) {
    event.preventDefault()
    toggleExpanded(nodeId)
    return
  }
  if (event.key === ESCAPE_KEY && isExpanded(nodeId)) {
    event.preventDefault()
    toggleExpanded(nodeId)
  }
}

function unfold(group: ReviewFoldGroup): void {
  const scope = props.analysis?.scope
  if (scope === undefined) return
  for (let index = 0; index < group.nodeIds.length; index += REVIEW_NODE_EXPANSION_BATCH_LIMIT) {
    emit('setNodesExpanded', {
      scope,
      nodeIds: group.nodeIds.slice(index, index + REVIEW_NODE_EXPANSION_BATCH_LIMIT),
      expanded: true,
    })
  }
}

function chooseDensity(density: ReviewDensity): void {
  const scope = props.analysis?.scope
  if (scope === undefined || props.densityBusy || density === props.density) return
  emit('setDensity', { providerAccountId: scope.providerAccountId, density })
}

function selectNode(node: ReviewNodeId): void {
  const file = props.analysis?.files.find(file => file.id === node.fileId)
  const scope = props.analysis?.scope
  if (file === undefined || scope === undefined) return
  const id = node.kind === 'section' ? `section:${file.id}:${node.sectionId}`
    : fullConstellation.value.fileNodeIds.find(id => {
      const card = fullConstellation.value.cards.get(id)
      return card?.kind === 'section' ? card.fileId === file.id : card?.kind === 'file' && card.file.id === file.id
    })
  if (id === undefined) return
  const index = steps.value.indexOf(id)
  if (index >= 0) { goToStep(index); return }
  const card = fullConstellation.value.cards.get(id)
  if (card === undefined || card.kind === 'fold') return
  pendingNodeId.value = id
  const nodeId: ReviewNodeId = card.kind === 'file' ? { kind: 'file', fileId: card.file.id }
    : { kind: 'section', fileId: card.fileId, sectionId: card.section.id }
  emit('setNodeExpanded', { scope, nodeId, expanded: true })
}

function selectFile(file: ReviewFile): void {
  selectNode({ kind: 'file', fileId: file.id })
}

function markCurrentRead(): void {
  const card = selectedId.value === null ? undefined : constellation.value.cards.get(selectedId.value)
  if (card?.kind === 'section') void marks.toggle({ kind: 'section', fileId: card.fileId, sectionId: card.section.id })
  else if (card?.kind === 'file') void marks.toggle({ kind: 'file', fileId: card.file.id })
}

const selectedFileId = computed(() => {
  const card = selectedId.value === null ? undefined : constellation.value.cards.get(selectedId.value)
  return card?.kind === 'section' ? card.fileId : card?.kind === 'file' ? card.file.id : null
})
const foldedSectionIds = computed(() => {
  const visible = new Set(steps.value)
  return fullConstellation.value.steps.filter(id => !visible.has(id))
})
const olderSections = computed(() => {
  const nodes = new Map<string, ReviewNodeId>()
  for (const mark of marks.marks.olderHead) {
    const node = marks.currentSection(mark.nodeId)
    if (node?.kind !== 'section' || !['olderHead', 'changed'].includes(marks.status(node))) continue
    const id = `section:${node.fileId}:${node.sectionId}`
    if (fullConstellation.value.cards.has(id)) nodes.set(id, node)
  }
  return [...nodes.values()]
})
const changedSections = computed(() => olderSections.value.filter(node => marks.status(node) === 'changed'))
function showOlderSection(): void {
  const node = changedSections.value[0] ?? olderSections.value[0]
  if (node !== undefined) selectNode(node)
}
const groupLabels = computed(() => {
  const groups = new Map<string, { id: string; title: string; left: number; top: number; width: number }>()
  for (const node of layout.value.nodes) {
    const card = constellation.value.cards.get(node.id)
    const source = layoutMode.value === 'source'
    const fileId = card?.kind === 'section' ? card.fileId : card?.kind === 'file' ? card.file.id : card?.group.nodeIds[0]?.fileId ?? null
    const id = source ? fileId : node.stackId
    if (id === undefined || id === null) continue
    const title = source ? pathByFileId.value.get(id) : stacks.value.find(stack => stack.id === id)?.title
    if (title === undefined) continue
    const previous = groups.get(id)
    const left = Math.min(previous?.left ?? node.x, node.x)
    const right = Math.max(previous === undefined ? node.x + node.width : previous.left + previous.width, node.x + node.width)
    groups.set(id, { id, title, left, width: right - left,
      top: source ? Math.min(previous?.top ?? node.y, node.y) : Math.max(previous?.top ?? 0, node.y + node.height) })
  }
  return [...groups.values()]
})

function canvasCenter(): { x: number; y: number } {
  const bounds = canvasRef.value?.getBoundingClientRect()
  if (bounds === undefined) return { x: 0, y: 0 }
  return { x: bounds.left + bounds.width / 2, y: bounds.top + bounds.height / 2 }
}

function zoomIn(): void {
  const center = canvasCenter()
  viewport.zoomAt(REVIEW_CANVAS_ZOOM_STEP, center.x, center.y)
}

function zoomOut(): void {
  const center = canvasCenter()
  viewport.zoomAt(1 / REVIEW_CANVAS_ZOOM_STEP, center.x, center.y)
}

function centerFromMinimap(point: { x: number; y: number }): void {
  viewport.centerOn({ left: point.x, top: point.y, width: 0, height: 0 }, false)
}

function chooseStack(stack: ReviewStack | null): void {
  pendingStackFocus.value = true
  emit('selectStack', stack)
  void nextTick(() => {
    if (!pendingStackFocus.value) return
    if (!measured.value) return
    pendingStackFocus.value = false
    focusStack(stack)
  })
}

function moveStack(direction: number): void {
  const ordinal = adjacentStackOrdinal(direction)
  const stackId = props.manifest?.stackIds[ordinal] ?? stacks.value[ordinal]?.id
  if (stackId === undefined) return
  const stack = stacks.value.find(entry => entry.id === stackId)
  if (stack === undefined) { emit('requestOrdinal', ordinal); return }
  announcement.value = nodeCopy.crossToStack(stack.title)
  pendingStackFocus.value = true
  emit('selectStack', stack)
}

function toggleExpandCurrent(): void {
  const id = currentStepId.value
  if (id === null) return
  toggleExpanded(id)
}

function focusMeasuredCanvas(stackFocus: boolean): void {
  if (!measured.value) return
  if (props.density === '0.1x') { viewport.fitToView(); return }
  if (stackFocus) {
    focusStack(stacks.value.find((stack) => stack.id === props.selectedStackId) ?? null)
    return
  }
  viewport.setZoom(1)
  const targetStep = steps.value[stepIndex.value]
  if (targetStep !== undefined) focusNode(targetStep, true, false)
}

watch(() => props.analysis?.scope, () => {
  selectedId.value = null
  pendingNodeId.value = null
  expandedCardIds.value = []
})
watch(steps, () => {
  const pendingIndex = pendingNodeId.value === null ? -1 : steps.value.indexOf(pendingNodeId.value)
  if (pendingIndex >= 0) {
    pendingNodeId.value = null
    goToStep(pendingIndex)
    return
  }
  const fallback = reviewSelectionFallback(selectedId.value, fullConstellation.value.nodes, new Set(steps.value))
  const stack = stacks.value.find(stack => stack.id === props.selectedStackId) ?? null
  const id = fallback ?? firstStepForStack(stack) ?? steps.value[0] ?? null
  if (id === selectedId.value) return
  if (id !== null) goToStep(steps.value.indexOf(id))
  else selectedId.value = null
}, { immediate: true })
watch(() => props.selectedStackId, (stackId) => {
  const currentStack = selectedId.value === null ? null : stackForStep(selectedId.value)
  if (stackId !== null && currentStack?.id !== stackId) focusStack(stacks.value.find(stack => stack.id === stackId) ?? null)
})
watch([layoutMode, () => props.density], () => {
  if (props.density === '0.1x') { void nextTick(viewport.fitToView); return }
  if (selectedId.value !== null) focusNode(selectedId.value, true)
})

watch(measured, (isMeasured, wasMeasured) => {
  if (!isMeasured || wasMeasured) return
  const stackFocus = pendingStackFocus.value
  const interactedBeforeMeasurement = viewport.interactionRevision.value !== measurementInteractionRevision.value
  measurementInteractionRevision.value = viewport.interactionRevision.value
  pendingStackFocus.value = false
  if (stackFocus || !interactedBeforeMeasurement) focusMeasuredCanvas(stackFocus)
})

onMounted(() => {
  const element = canvasRef.value
  if (element !== null) viewport.attach(element)
})

defineExpose({
  chooseDensity,
  markCurrentRead,
  selectNode,
  nextStep,
  previousStep,
  nextFile,
  previousFile,
  nextStack: () => moveStack(1),
  previousStack: () => moveStack(-1),
  toggleExpandCurrent,
  zoomIn,
  zoomOut,
  zoomToFit: () => viewport.fitToView(),
})
</script>

<template>
  <section
    class="review-constellation"
    :aria-label="copy.canvas"
  >
    <span v-if="busy && phase" class="sr-only" role="status">{{ REVIEW_REPOSITORY_PHASE_COPY[phase] }}</span>
    <aside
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
    <section
      ref="canvasRef"
      class="review-canvas"
    >
      <div v-if="progress !== null && progress.phase !== 'complete'"
        class="review-constellation-progress"
        role="status"
        data-ui="review-constellation.progress">
        <span>{{ progressDetail }}</span>
        <progress :value="progressFraction" :max="REVIEW_PROGRESS_MAX" :aria-label="progressDetail" />
      </div>
      <div v-if="selectedStackId !== null && manifest?.stackIds.includes(selectedStackId) && !stacks.some(stack => stack.id === selectedStackId)"
        class="review-constellation-empty">
        <p v-if="pageErrors[manifest?.stackIds.indexOf(selectedStackId) ?? -1]">{{ copy.pageUnavailable }}</p>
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
        <div
          class="review-canvas-stage"
          :class="{ panning: viewport.isPanning.value, simplified }"
          role="tree"
          :aria-label="REVIEW_CANVAS_ARIA.tree"
          :style="stageStyle"
        >
          <div v-for="group in groupLabels" :key="group.id" class="review-stack-label"
            :class="{ source: layoutMode === 'source' }"
            :style="{ left: `${group.left}px`, top: `${group.top}px`, width: `${group.width}px` }">{{ group.title }}</div>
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
            <path
              v-for="edge in visibleEdges"
              :key="edge.id"
              class="review-constellation-edge"
              :class="{ active: activeEdgeIds.has(edge.id) }"
              :d="detailedEdges ? edge.path : edge.straightPath"
              marker-end="url(#review-constellation-arrow)"
            />
            <text v-for="edge in visibleEdges.filter(edge => detailedEdges && density !== '0.1x' && edge.explanation !== null)" :key="`label:${edge.id}`"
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
            <button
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
            </button>
            <button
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

            </button>
            <template v-else-if="placed.card.kind === 'section'">
              <GcReviewCanvasCard
                :section="placed.card.section"
                :density="density"
                :step-number="steps.indexOf(placed.node.id) + 1"
                :diff="diffFor(placed.card.fileId)"
                :diff-loading="props.fileDiffs[placed.card.fileId]?.loading ?? false"
                :diff-error="props.fileDiffs[placed.card.fileId]?.error ?? null"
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
                    :aria-busy="!props.fileDiffs[placed.card.fileId]?.error && (props.fileDiffs[placed.card.fileId]?.loading || diffFor(placed.card.fileId) === null)"
                  >
                    <p v-if="props.fileDiffs[placed.card.fileId]?.error" role="status">{{ nodeCopy.diffUnavailable }}</p>
                    <div v-else-if="diffFor(placed.card.fileId) === null" class="review-canvas-expanded-pending" :aria-label="nodeCopy.diffLoading">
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
                    <p v-else-if="diffFor(placed.card.fileId) !== null">
                      {{ nodeCopy.diffEmpty }}
                    </p>
                  </div>
                </template>
              </GcReviewCanvasCard>
            </template>
            <GcReviewFoldCard
              v-else
              :group="placed.card.group"
              :preview-title="placed.card.previewTitle"
              @unfold="unfold"
            />
          </div>
        </div>
        </div>
        <div class="review-canvas-overlay">
          <div class="review-canvas-toolbar">
            <span>{{ density === '0.1x' ? designCopy.wholeReview : stacks.find(stack => stack.id === selectedStackId)?.title ?? designCopy.wholeReview }}</span>
            <div class="review-constellation-view" role="group" :aria-label="designCopy.layout">
              <button type="button" :aria-pressed="layoutMode === 'tree'" @click="layoutMode = 'tree'">{{ copy.treeView }}</button>
              <button type="button" :aria-pressed="layoutMode === 'source'" @click="layoutMode = 'source'">{{ designCopy.sourceOrder }}</button>
            </div>
          </div>
          <div v-if="olderSections.length > 0" class="review-rereview-banner" role="status">
            <span>{{ changedSections.length > 0 ? designCopy.changedHead(changedSections.length) : designCopy.olderHead(olderSections.length) }}</span>
            <button type="button" @click="showOlderSection">{{ changedSections.length > 0 ? designCopy.showChangedSection : designCopy.showOlderSection }}</button>
          </div>
      <GcReviewCanvasMinimap
        v-if="minimapVisible"
        class="review-canvas-minimap-slot"
        :nodes="minimapNodes"
        :selected-id="currentStepId"
        :content-width="layout.width"
        :content-height="layout.height"
        :visible-rect="viewport.visibleRect.value"
        @center="centerFromMinimap"
      />

          <div
            class="review-canvas-zoom"
            role="group"
            :aria-label="REVIEW_CANVAS_ARIA.zoomPercent(zoomPercent)"
          >
            <button
              type="button"
              :aria-label="REVIEW_CANVAS_ARIA.zoomOut"
              @click="zoomOut"
            >
              <GcIcon
                :name="REVIEW_CANVAS_ICONS.zoomOut"
                size="control"
              />
            </button>
            <button
              type="button"
              :aria-label="REVIEW_CANVAS_ARIA.zoomToFit"
              @click="viewport.fitToView"
            >
              <GcIcon
                :name="REVIEW_CANVAS_ICONS.fit"
                size="control"
              />
            </button>
            <button
              type="button"
              :aria-label="REVIEW_CANVAS_ARIA.zoomIn"
              @click="zoomIn"
            >
              <GcIcon
                :name="REVIEW_CANVAS_ICONS.zoomIn"
                size="control"
              />
            </button>
          </div>
          <p
            class="review-constellation-step"
            data-review-canvas-pill
            :aria-label="positionLabel"
          >
            {{ stepCounter }}
          </p>
        </div>
      </template>
    </section>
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
.review-constellation-progress {
  position: absolute;
  z-index: 1;
  top: var(--gc-size-8);
  left: var(--gc-size-8);
  display: grid;
  gap: var(--gc-size-4);
  max-width: calc(100% - var(--gc-size-8) * 2);
  padding: var(--gc-size-8);
  border: var(--gc-size-1) solid var(--gc-bd);
  background: var(--gc-review-canvas-bg);
}
.review-constellation-progress progress { width: 100%; }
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
.review-canvas-zoom {
  position: absolute;
  top: var(--gc-size-48);
  right: var(--gc-size-10);
  display: inline-flex;
  gap: var(--gc-size-2);
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-review-overlay-radius);
  background: var(--gc-review-overlay-bg);
  padding: var(--gc-size-2);
  pointer-events: auto;
}
.review-canvas-zoom button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: var(--gc-review-node-chrome-size);
  height: var(--gc-review-node-chrome-size);
  border-radius: var(--gc-size-6);
  color: var(--gc-tx2);
  cursor: pointer;
}
.review-canvas-zoom button:hover { background: var(--gc-elev2); color: var(--gc-tx); }
.review-canvas-zoom button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-canvas-minimap-slot {
  position: absolute;
  bottom: var(--gc-size-10);
  right: var(--gc-size-10);
  pointer-events: auto;
  background: var(--gc-panel);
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
.review-constellation-edge {
  fill: none;
  stroke: var(--gc-review-edge);
  stroke-width: var(--gc-size-1);
  stroke-linecap: round;
}
.review-constellation-edge.active {
  stroke: var(--gc-review-edge-active);
  stroke-width: var(--gc-size-1_5);
  opacity: 1;
}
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
