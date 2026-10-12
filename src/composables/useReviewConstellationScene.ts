import { computed, ref } from 'vue'
import type { Ref } from 'vue'
import { CANVAS_MINIMAP, CANVAS_OVERLAY_INSET } from '@/constants/canvas'
import { useCanvasViewport } from '@/composables/useCanvasViewport'
import { buildReviewConstellation, computeReviewCanvasLayout, computeReviewSourceLayout, reviewCanvasFileNodeId } from '@/composables/useReviewConstellationLayout'
import type { ReviewCanvasCard, ReviewCanvasMinimapNode, ReviewCanvasNode, ReviewCanvasNodeSize } from '@/composables/useReviewConstellationLayout'
import type { useReviewDensity } from '@/composables/useReviewDensity'
import type { ReviewConstellationProps } from '@/composables/reviewConstellationTypes'
import { reviewGroupLabels, reviewNodeRect, reviewNodeStyle, reviewOverviewPaths, reviewRelationEdgeStyle, visibleReviewEdges, visibleReviewNodes, visibleReviewRelationEdges } from '@/composables/reviewConstellationGeometry'
import { REVIEW_CANVAS_CARD_WIDTH_BY_DENSITY, REVIEW_CANVAS_FILE_WIDTH_PX, REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX, REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX, REVIEW_CANVAS_FIT_PADDING_PX, REVIEW_CANVAS_MINIMAP, REVIEW_CANVAS_WINDOW_THRESHOLD, REVIEW_CANVAS_SIMPLIFY_ZOOM, REVIEW_CANVAS_EDGE_DETAIL_ZOOM, REVIEW_CANVAS_TILE_LABEL_MIN_WIDTH_PX, REVIEW_CANVAS_TILE_LABEL_MIN_HEIGHT_PX, REVIEW_CANVAS_TILE_FONT_PX, reviewCanvasCardHeight, reviewCanvasFileHeight } from '@/constants/reviewCanvas'
import type { ReviewSection, ReviewStack } from '@/types/generated/bindings'

export interface PlacedCard { node: ReviewCanvasNode; card: ReviewCanvasCard }

export function useReviewConstellationScene(
  props: Readonly<Required<ReviewConstellationProps>>,
  view: ReturnType<typeof useReviewDensity>,
  expandedCardIds: Ref<readonly string[]>,
  selectedId: Ref<string | null>,
  hoveredNodeId: Ref<string | null>,
  layoutMode: Ref<'tree' | 'source'>,
) {
const nodeSizes = computed<ReadonlyMap<string, ReviewCanvasNodeSize>>(() => {
  const sizes = new Map<string, ReviewCanvasNodeSize>()
  for (const file of props.analysis?.files ?? []) {
    sizes.set(reviewCanvasFileNodeId(file.id), { width: REVIEW_CANVAS_FILE_WIDTH_PX, height: reviewCanvasFileHeight(file) })
    for (const section of file.sectionTree?.sections ?? []) {
      sizes.set(`section:${file.id}:${section.id}`, {
        width: REVIEW_CANVAS_CARD_WIDTH_BY_DENSITY[props.density],
        height: reviewCanvasCardHeight(section, props.density),
      })
    }
  }
  for (const id of expandedCardIds.value) {
    sizes.set(id, { width: REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX, height: REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX })
  }
  return sizes
})
const constellation = computed(() => props.density === '0.1x'
  ? buildReviewConstellation(props.analysis, props.analysis?.files ?? [],
    new Map<string, readonly ReviewSection[]>(), [], null, nodeSizes.value)
  : buildReviewConstellation(props.analysis, view.visibleFiles.value, view.visibleSections.value,
    view.foldGroups.value, null, nodeSizes.value))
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
const minimapVisible = computed(() => layout.value.nodes.length >= REVIEW_CANVAS_MINIMAP.minNodes)
const minimapOpen = ref(false)
const viewport = useCanvasViewport(() => ({ width: layout.value.width, height: layout.value.height }),
  () => true, Number.EPSILON, () => ({
    left: REVIEW_CANVAS_FIT_PADDING_PX, top: REVIEW_CANVAS_FIT_PADDING_PX,
    right: REVIEW_CANVAS_FIT_PADDING_PX
      + (minimapOpen.value && minimapVisible.value ? CANVAS_MINIMAP.width + CANVAS_OVERLAY_INSET : 0),
    bottom: REVIEW_CANVAS_FIT_PADDING_PX
      + (minimapOpen.value && minimapVisible.value ? CANVAS_MINIMAP.height + CANVAS_OVERLAY_INSET : 0),
  }))

const currentStepId = computed(() => selectedId.value)
const stacks = computed<readonly ReviewStack[]>(() => props.analysis?.stacks ?? [])
const zoomPercent = computed(() => Math.round(viewport.zoom.value * 100))
const simplified = computed(() => viewport.zoom.value < REVIEW_CANVAS_SIMPLIFY_ZOOM)
const detailedEdges = computed(() => viewport.zoom.value >= REVIEW_CANVAS_EDGE_DETAIL_ZOOM)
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

const nodeRect = reviewNodeRect
const nodeStyle = reviewNodeStyle
const relationEdgeStyle = reviewRelationEdgeStyle
const visibleNodes = computed<readonly ReviewCanvasNode[]>(() => props.density === '0.1x'
  ? layout.value.nodes
  : visibleReviewNodes(layout.value.nodes, viewport.visibleRect.value, currentStepId.value, windowed.value))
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
const visibleEdges = computed(() => visibleReviewEdges(layout.value, viewport.visibleRect.value))
const visibleRelationEdges = computed(() => visibleReviewRelationEdges(
  layout.value, viewport.visibleRect.value, focusedNodeId.value, activeRelationEdgeIds.value,
))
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

const minimapNodes = computed<readonly ReviewCanvasMinimapNode[]>(() => layout.value.nodes.map((node) => ({
  id: node.id,
  x: node.x,
  y: node.y,
  width: node.width,
  height: node.height,
  priority: priorityByNodeId.value.get(node.id) ?? 'skim',
})))
const overviewPaths = computed(() => simplified.value ? reviewOverviewPaths(layout.value.nodes, priorityByNodeId.value) : [])
function tileLabelVisible(node: ReviewCanvasNode): boolean {
  return node.width * viewport.zoom.value >= REVIEW_CANVAS_TILE_LABEL_MIN_WIDTH_PX
    && node.height * viewport.zoom.value >= REVIEW_CANVAS_TILE_LABEL_MIN_HEIGHT_PX
}

const tileLabelStyle = computed(() => ({ fontSize: `${REVIEW_CANVAS_TILE_FONT_PX / viewport.zoom.value}px` }))

function toggleMinimap(): void {
  minimapOpen.value = !minimapOpen.value
  if (measured.value) viewport.fitToView()
}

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

const groupLabels = computed(() => reviewGroupLabels(
  layout.value, constellation.value.cards, layoutMode.value === 'source', pathByFileId.value, stacks.value,
))
return { constellation, fullConstellation, layout, minimapVisible, minimapOpen, viewport, currentStepId, stacks,
  zoomPercent, simplified, detailedEdges, pathByFileId, priorityByNodeId, nodePositions, windowed, measured,
  measurementInteractionRevision, nodeRect, visibleNodes, placedCards, previewFileIds, visibleEdges,
  visibleRelationEdges, activeEdgeIds, focusedNodeId, activeRelationEdgeIds, setHoveredNode,
  relationEdgeStyle, minimapNodes, overviewPaths, tileLabelVisible, tileLabelStyle, toggleMinimap,
  panStyle, stageStyle, nodeStyle, groupLabels }
}
