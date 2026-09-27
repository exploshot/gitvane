<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSkeleton from '@/components/atoms/GcSkeleton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcReviewCanvasCard from '@/components/molecules/GcReviewCanvasCard.vue'
import GcReviewCanvasMinimap from '@/components/molecules/GcReviewCanvasMinimap.vue'
import GcReviewCommentableDiff from '@/components/molecules/GcReviewCommentableDiff.vue'
import GcReviewDensityControl from '@/components/molecules/GcReviewDensityControl.vue'
import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import GcReviewStackRail from '@/components/molecules/GcReviewStackRail.vue'
import { reviewCanvasRectIntersects, useReviewCanvasViewport } from '@/composables/useReviewCanvasViewport'
import { useReviewConstellationLayout } from '@/composables/useReviewConstellationLayout'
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
  REVIEW_CANVAS_ARIA,
  REVIEW_CANVAS_ICONS,
  REVIEW_CANVAS_NODE_COPY as nodeCopy,
  REVIEW_CONSTELLATION_COPY as copy,
  REVIEW_RECOVERY_COPY,
} from '@/constants/reviewAnalysis'
import {
  REVIEW_CANVAS_CULL_MARGIN_PX,
  REVIEW_CANVAS_EDGE_DETAIL_ZOOM,
  REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX,
  REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX,
  REVIEW_CANVAS_MAX_RENDERED_NODES,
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
import type {
  DiffFile,
  ProviderReviewComment,
  ReviewRepositoryPhase,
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

interface ReviewDetailOpenRequest {
  trigger: HTMLElement
  origin: { left: number; top: number; width: number; height: number }
  diff: DiffFile
  anchor: ReviewAnchor | null
}

const ESCAPE_KEY = 'Escape'
const GROUP_FOCUS_ZOOM = 0.8

const props = withDefaults(defineProps<{
  analysis: ReviewAnalysis | null
  density: ReviewDensity
  densityBusy?: boolean
  expandedNodes?: readonly ReviewNodeId[]
  selectedStackId?: string | null
  loading?: boolean
  phase?: ReviewRepositoryPhase | null
  analyzing?: boolean
  error?: string | null
  canRecover?: boolean
  recovering?: boolean
  nodeDiff?: DiffFile | null
  nodeDiffLoading?: boolean
  nodeDiffError?: string | null
  reviewTabId?: string | null
  baseOid?: string | null
  headOid?: string | null
  comments?: readonly ProviderReviewComment[]
  prAuthor?: string
  localAnalysisMode?: boolean
}>(), {
  expandedNodes: () => [],
  selectedStackId: null,
  densityBusy: false,
  loading: false,
  analyzing: false,
  phase: null,
  error: null,
  canRecover: false,
  recovering: false,
  nodeDiff: null,
  nodeDiffLoading: false,
  nodeDiffError: null,
  reviewTabId: null,
  baseOid: null,
  headOid: null,
  comments: () => [],
  prAuthor: '',
  localAnalysisMode: false,
})

const emit = defineEmits<{
  dependencyDetails: [anchor: HTMLElement | null]
  openDetail: [request: ReviewDetailOpenRequest]
  selectAnchor: [anchor: ReviewAnchor]
  setDensity: [request: SetReviewDensityRequest]
  setNodeExpanded: [request: SetReviewNodeExpandedRequest]
  selectStack: [stack: ReviewStack | null]
  analyze: []
  recover: []
}>()

defineSlots<{ detail?(): unknown }>()

const expandedCardIds = ref<readonly string[]>([])
const anchorIndexes = ref<ReadonlyMap<string, number>>(new Map())
const retainedDiffs = ref<ReadonlyMap<string, DiffFile>>(new Map())
const stepIndex = ref(0)
const announcement = ref('')
const sourceFileIds = ref<readonly string[]>([])
const canvasRef = ref<HTMLElement | null>(null)
const hoveredNodeId = ref<string | null>(null)
const pendingStackFocus = ref(false)

const view = useReviewDensity(() => props.analysis, () => props.density, () => props.expandedNodes)
const nodeSizes = computed<ReadonlyMap<string, ReviewCanvasNodeSize>>(() => {
  const sizes = new Map<string, ReviewCanvasNodeSize>()
  for (const id of expandedCardIds.value) {
    sizes.set(id, { width: REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX, height: REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX })
  }
  return sizes
})
const { constellation, layout } = useReviewConstellationLayout(
  () => props.analysis,
  () => view.visibleFiles.value,
  () => view.visibleSections.value,
  () => view.foldGroups.value,
  () => props.selectedStackId,
  () => nodeSizes.value,
)
const viewport = useReviewCanvasViewport(() => ({ width: layout.value.width, height: layout.value.height }))

const steps = computed(() => constellation.value.steps)
const stepTotal = computed(() => steps.value.length)
const stepNumber = computed(() => (stepTotal.value === 0 ? 0 : Math.min(stepIndex.value + 1, stepTotal.value)))
const stepCounter = computed(() => copy.stepCounter(stepNumber.value, stepTotal.value))
const busy = computed(() => props.loading || props.analyzing)
const busyLabel = computed(() => props.phase === null
  ? (props.analyzing ? REVIEW_ANALYSIS_COPY.analyzing : REVIEW_ANALYSIS_COPY.loading)
  : REVIEW_REPOSITORY_PHASE_COPY[props.phase])
const currentStepId = computed<string | null>(() => steps.value[stepIndex.value] ?? null)
const stacks = computed<readonly ReviewStack[]>(() => props.analysis?.stacks ?? [])
const stackNumber = computed(() => {
  const index = stacks.value.findIndex((stack) => stack.id === props.selectedStackId)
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
  const mounted = kept.slice(0, REVIEW_CANVAS_MAX_RENDERED_NODES)
  if (selected !== undefined && !mounted.includes(selected)) {
    mounted[mounted.length - 1] = selected
  }
  return mounted
})

const placedCards = computed<readonly PlacedCard[]>(() => {
  const placed: PlacedCard[] = []
  for (const node of visibleNodes.value) {
    const card = constellation.value.cards.get(node.id)
    if (card !== undefined) placed.push({ node, card })
  }
  return placed
})

const visibleNodeIds = computed(() => new Set(visibleNodes.value.map((node) => node.id)))
const visibleEdges = computed(() => layout.value.edges.filter((edge) =>
  visibleNodeIds.value.has(edge.parentId) || visibleNodeIds.value.has(edge.childId)))
const visibleRelationEdges = computed(() => {
  const onscreen = new Set(layout.value.nodes
    .filter((node) => reviewCanvasRectIntersects(viewport.visibleRect.value, nodeRect(node)))
    .map((node) => node.id))
  return layout.value.relationEdges.filter((edge) => activeRelationEdgeIds.value.has(edge.id)
    && (onscreen.has(edge.fromId) || onscreen.has(edge.toId)))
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
  transform: `scale(${viewport.zoom.value})`,
  transformOrigin: 'top left',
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
  if (card.kind === 'section') activateSection(card.section)
  focusNode(card.id, true)
}

function nodeStyle(node: ReviewCanvasNode): Record<string, string> {
  return { left: `${node.x}px`, top: `${node.y}px`, width: `${node.width}px`, height: `${node.height}px` }
}

function anchorOf(section: ReviewSection): ReviewAnchor | null {
  return section.changedLineRanges[0] ?? null
}

function anchorIndexOf(nodeId: string): number {
  return anchorIndexes.value.get(nodeId) ?? 0
}

function setAnchorIndex(nodeId: string, index: number): void {
  anchorIndexes.value = new Map(anchorIndexes.value).set(nodeId, index)
}

function selectedAnchorFor(nodeId: string, section: ReviewSection): ReviewAnchor | null {
  return section.changedLineRanges[anchorIndexOf(nodeId)] ?? anchorOf(section)
}

function isExpanded(nodeId: string): boolean {
  return expandedCardIds.value.includes(nodeId)
}

function diffFor(fileId: string): DiffFile | null {
  const path = pathByFileId.value.get(fileId)
  if (path === undefined) return null
  return retainedDiffs.value.get(path) ?? null
}

function hasLongDiff(diff: DiffFile | null): boolean {
  return (diff?.hunks.reduce((total, hunk) => total + hunk.lines.length, 0) ?? 0) > REVIEW_CARD_LONG_DIFF_LINE_THRESHOLD
}

function emitDetailOpen(trigger: HTMLElement, nodeId: string, section: ReviewSection, diff: DiffFile | null): void {
  if (diff === null) return
  activateSection(section)
  const node = trigger.closest<HTMLElement>('[data-review-canvas-node]') ?? trigger
  const bounds = node.getBoundingClientRect()
  emit('openDetail', {
    trigger,
    origin: { left: bounds.left, top: bounds.top, width: bounds.width, height: bounds.height },
    diff,
    anchor: selectedAnchorFor(nodeId, section),
  })
}

function openDetailFromCanvasTrigger(trigger: HTMLElement, nodeId: string, section: ReviewSection, diff: DiffFile | null): void {
  emitDetailOpen(trigger, nodeId, section, diff)
}

function commentCountFor(fileId: string): number {
  const path = pathByFileId.value.get(fileId)
  if (path === undefined) return 0
  return props.comments.filter((comment) => comment.path === path).length
}

function focusNode(id: string, force = false, defer = true): void {
  const focus = (): void => {
    const node = layout.value.nodes.find((candidate) => candidate.id === id)
    if (node !== undefined) viewport.centerOn(nodeRect(node), true, force)
  }
  if (defer) void nextTick(focus)
  else focus()
}

function firstStepForStack(stack: ReviewStack | null): string | null {
  return steps.value.find((id) => {
    const card = constellation.value.cards.get(id)
    return card?.kind === 'section'
      && card.section.changedLineRanges.length > 0
      && (stack === null || stack.fileIds.includes(card.fileId))
  }) ?? null
}

function focusStack(stack: ReviewStack | null): void {
  const id = firstStepForStack(stack)
  if (id === null) return
  const index = steps.value.indexOf(id)
  if (index >= 0) {
    stepIndex.value = index
    const card = constellation.value.cards.get(id)
    if (card?.kind === 'section') {
      setAnchorIndex(id, 0)
      const anchor = selectedAnchorFor(id, card.section)
      if (anchor !== null) emit('selectAnchor', anchor)
    }
  }
  viewport.setZoom(GROUP_FOCUS_ZOOM)
  focusNode(id, true)
}

function goToStep(index: number): void {
  if (stepTotal.value === 0) return
  const clamped = Math.min(Math.max(index, 0), stepTotal.value - 1)
  stepIndex.value = clamped
  const id = steps.value[clamped]
  if (id === undefined) return
  const section = sectionByStep.value.get(id)
  if (section === undefined) return
  const anchor = selectedAnchorFor(id, section)
  if (anchor !== null) emit('selectAnchor', anchor)
  announcement.value = copy.movedTo(section.title, clamped + 1, stepTotal.value)
  const restoreDetail = simplified.value
  if (restoreDetail) viewport.setZoom(1)
  focusNode(id, restoreDetail)
}

function stackForStep(id: string): ReviewStack | null {
  const node = layout.value.nodes.find((candidate) => candidate.id === id)
  return stacks.value.find((stack) => stack.id === node?.stackId) ?? null
}

function adjacentStack(direction: number): ReviewStack | null {
  const currentStackId = props.selectedStackId ?? (currentStepId.value === null ? null : stackForStep(currentStepId.value)?.id)
  const index = stacks.value.findIndex((stack) => stack.id === currentStackId)
  if (index < 0) return null
  return stacks.value[index + direction] ?? null
}

function remainingAnchors(nodeId: string, direction: number): boolean {
  if (!isExpanded(nodeId)) return false
  const section = sectionByStep.value.get(nodeId)
  if (section === undefined) return false
  const next = anchorIndexOf(nodeId) + direction
  return next >= 0 && next < section.changedLineRanges.length
}

function neighbourStep(nodeId: string, direction: number): number | null {
  const index = steps.value.indexOf(nodeId)
  if (index < 0) return null
  const target = index + direction
  const targetId = steps.value[target]
  if (targetId === undefined) return null
  if (stackForStep(nodeId)?.id !== stackForStep(targetId)?.id) return null
  return target
}

function stepFrom(nodeId: string, direction: number): void {
  if (remainingAnchors(nodeId, direction)) {
    const section = sectionByStep.value.get(nodeId)
    if (section === undefined) return
    const next = anchorIndexOf(nodeId) + direction
    setAnchorIndex(nodeId, next)
    const anchor = section.changedLineRanges[next]
    if (anchor !== undefined) emit('selectAnchor', anchor)
    announcement.value = nodeCopy.anchorPosition(next + 1, section.changedLineRanges.length)
    return
  }
  const neighbour = neighbourStep(nodeId, direction)
  if (neighbour !== null) {
    goToStep(neighbour)
    return
  }
  const stack = adjacentStack(direction)
  if (stack === null) return
  announcement.value = nodeCopy.crossToStack(stack.title)
  pendingStackFocus.value = true
  emit('selectStack', stack)
}

function stepDisabled(nodeId: string, direction: number): boolean {
  return !remainingAnchors(nodeId, direction)
    && neighbourStep(nodeId, direction) === null
    && adjacentStack(direction) === null
}

function activateSection(section: ReviewSection): void {
  const index = steps.value.findIndex((step) => sectionByStep.value.get(step)?.id === section.id)
  if (index >= 0) goToStep(index)
}

const fileStartIndexes = computed<readonly number[]>(() => {
  const starts: number[] = []
  let currentFileId: string | null = null
  steps.value.forEach((step, index) => {
    const card = constellation.value.cards.get(step)
    if (card === undefined || card.kind !== 'section') return
    if (card.fileId !== currentFileId) {
      currentFileId = card.fileId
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
  const id = steps.value[index]
  if (id === undefined) return
  const stack = stackForStep(id)
  if (stack !== null && currentStepId.value !== null && stack.id !== stackForStep(currentStepId.value)?.id) {
    announcement.value = nodeCopy.crossToStack(stack.title)
    pendingStackFocus.value = true
    emit('selectStack', stack)
    return
  }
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
  for (const nodeId of group.nodeIds) emit('setNodeExpanded', { scope, nodeId, expanded: true })
}

function chooseDensity(density: ReviewDensity): void {
  const scope = props.analysis?.scope
  if (scope === undefined || props.densityBusy || density === props.density) return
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
  const stack = adjacentStack(direction)
  if (stack === null) return
  announcement.value = nodeCopy.crossToStack(stack.title)
  pendingStackFocus.value = true
  emit('selectStack', stack)
}

function toggleExpandCurrent(): void {
  const id = currentStepId.value
  if (id === null) return
  toggleExpanded(id)
}

watch(() => props.nodeDiff, (diff) => {
  if (diff === null) return
  const path = diff.newPath ?? diff.oldPath
  if (path === null) return
  retainedDiffs.value = new Map(retainedDiffs.value).set(path, diff)
}, { immediate: true })

function focusMeasuredCanvas(stackFocus: boolean): void {
  if (!measured.value) return
  if (stackFocus) {
    focusStack(stacks.value.find((stack) => stack.id === props.selectedStackId) ?? null)
    return
  }
  viewport.setZoom(1)
  const targetStep = steps.value[stepIndex.value]
  if (targetStep !== undefined) focusNode(targetStep, false, false)
}

watch(() => [props.analysis?.scope.headOid, props.selectedStackId, props.density] as const, ([, stackId], [, previousStackId]) => {
  const selectedStepId = stackId === previousStackId ? currentStepId.value : null
  const stackFocus = pendingStackFocus.value
  pendingStackFocus.value = false
  announcement.value = ''
  expandedCardIds.value = []
  anchorIndexes.value = new Map()
  retainedDiffs.value = new Map()
  void nextTick(() => {
    const retainedIndex = selectedStepId === null ? -1 : steps.value.indexOf(selectedStepId)
    stepIndex.value = retainedIndex >= 0 ? retainedIndex : 0
    if (!measured.value) {
      pendingStackFocus.value = stackFocus
      return
    }
    focusMeasuredCanvas(stackFocus)
  })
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
    <aside
      class="review-rail"
      role="group"
      :aria-label="copy.toolbar"
    >
      <GcReviewDensityControl
        :density="density"
        :shown="view.visibleCount.value"
        :folded="view.foldedCount.value"
        :busy="analysis === null || busy || densityBusy"
        @update:density="chooseDensity"
      />
      <GcReviewStackRail
        v-if="analysis"
        class="review-rail-stacks"
        :analysis="analysis"
        :selected-stack-id="selectedStackId"
        @select="chooseStack"
      />
    </aside>
    <section
      ref="canvasRef"
      class="review-canvas"
    >
      <div
        v-if="error"
        class="review-constellation-error"
        role="alert"
      >
        <p class="review-constellation-error-message">
          {{ error }}
        </p>
        <GcButton
          variant="primary"
          :disabled="actionDisabled"
          @click="primaryAction"
        >
          {{ actionLabel }}
        </GcButton>
      </div>
      <div
        v-if="busy"
        class="review-constellation-busy"
        role="status"
      >
        <p>
          {{ busyLabel }}
        </p>
        <GcSkeleton :lines="4" />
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
          v-if="!error"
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
              :fill="`var(--gc-review-${overview.priority})`"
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
              :marker-end="detailedEdges ? 'url(#review-constellation-arrow)' : undefined"
            />
            <path
              v-for="edge in visibleRelationEdges"
              :key="edge.id"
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
            @keydown="onNodeKeydown(placed.node.id, $event)"
            @mouseenter="setHoveredNode(placed.node.id)"
            @mouseleave="setHoveredNode(null)"
          >
            <button
              v-if="simplified"
              type="button"
              class="review-canvas-tile"
              :data-review-canvas-file="placed.card.kind === 'file' ? placed.card.file.id : undefined"
              :class="`review-canvas-tile-${priorityByNodeId.get(placed.node.id)}`"
              :title="compactTitle(placed.card)"
              :aria-label="compactTitle(placed.card)"
              @click="activateCompactCard(placed.card)"
            >
              <span v-if="tileLabelVisible(placed.node)" :style="tileLabelStyle">{{ compactTitle(placed.card) }}</span>
            </button>
            <div
              v-else-if="placed.card.kind === 'file'"
              class="review-constellation-file"
              :data-review-canvas-file="placed.card.file.id"
            >
              <span class="review-constellation-path">
                {{ placed.card.file.path }}
              </span>
              <div
                class="review-constellation-view"
                role="group"
                :aria-label="copy.viewToggle(placed.card.file.path)"
              >
                <button
                  type="button"
                  :aria-pressed="!isSourceView(placed.card.file.id)"
                  @click="showTree(placed.card.file.id)"
                >
                  {{ copy.treeView }}
                </button>
                <button
                  type="button"
                  :aria-pressed="isSourceView(placed.card.file.id)"
                  @click="showSource(placed.card.file.id)"
                >
                  {{ copy.sourceView }}
                </button>
              </div>
            </div>
            <template v-else-if="placed.card.kind === 'section'">
              <GcReviewCanvasCard
                :section="placed.card.section"
                :file-id="placed.card.fileId"
                :path="pathByFileId.get(placed.card.fileId) ?? placed.card.fileId"
                :active="placed.node.id === currentStepId"
                :current="placed.node.id === currentStepId"
                :expanded="isExpanded(placed.node.id)"
                :comment-count="commentCountFor(placed.card.fileId)"
                :step-prev-disabled="stepDisabled(placed.node.id, -1)"
                :step-next-disabled="stepDisabled(placed.node.id, 1)"
                :full-detail-available="hasLongDiff(diffFor(placed.card.fileId))"
                @activate="activateSection"
                @update:expanded="toggleExpanded(placed.node.id)"
                @step-prev="stepFrom(placed.node.id, -1)"
                @step-next="stepFrom(placed.node.id, 1)"
                @open-detail="openDetailFromCanvasTrigger($event, placed.node.id, placed.card.section, diffFor(placed.card.fileId))"
              >
                <template #expanded>
                  <div
                    class="review-canvas-node-diff"
                    data-review-canvas-diff
                  >
                    <p
                      v-if="nodeDiffError"
                      role="alert"
                      class="review-canvas-node-diff-error"
                    >
                      {{ nodeDiffError }}
                    </p>
                    <p
                      v-else-if="nodeDiffLoading && diffFor(placed.card.fileId) === null"
                      role="status"
                    >
                      {{ nodeCopy.diffLoading }}
                    </p>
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
                        :selected-anchor="selectedAnchorFor(placed.node.id, placed.card.section)"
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
                    <p v-else>
                      {{ nodeCopy.diffUnavailable }}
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
          <GcReviewCanvasMinimap
            v-if="minimapVisible"
            class="review-canvas-minimap-slot"
            :nodes="minimapNodes"
            :content-width="layout.width"
            :content-height="layout.height"
            :visible-rect="viewport.visibleRect.value"
            @center="centerFromMinimap"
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
.review-rail-stacks { min-height: 0; }
.review-canvas {
  position: relative;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
  background: var(--gc-review-canvas-bg);
  background-image:
    linear-gradient(to right, var(--gc-review-canvas-grid) var(--gc-size-1), transparent var(--gc-size-1)),
    linear-gradient(to bottom, var(--gc-review-canvas-grid) var(--gc-size-1), transparent var(--gc-size-1));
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
.review-canvas-zoom {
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
.review-canvas-minimap-slot { pointer-events: auto; }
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
.review-canvas-node-diff-error { color: var(--gc-red); padding: var(--gc-size-8); }
.review-canvas-tile {
  width: 100%;
  height: 100%;
  overflow: hidden;
  border: var(--gc-size-2) solid var(--gc-review-skim);
  border-radius: var(--gc-review-node-radius);
  background: var(--gc-review-node-bg);
  padding: var(--gc-size-8);
  color: var(--gc-tx);
  text-align: left;
  text-overflow: ellipsis;
  white-space: nowrap;
  cursor: pointer;
}
.review-canvas-tile-primary { border-color: var(--gc-review-primary); }
.review-canvas-tile-secondary { border-color: var(--gc-review-secondary); }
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
</style>
