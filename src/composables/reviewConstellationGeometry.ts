import { canvasRectIntersects } from '@/composables/useCanvasViewport'
import type { CanvasRect } from '@/composables/useCanvasViewport'
import type { ReviewCanvasCard, ReviewCanvasLayout, ReviewCanvasNode, ReviewCanvasRelationEdge } from '@/composables/useReviewConstellationLayout'
import {
  REVIEW_CANVAS_ARROW_GAP_PX,
  REVIEW_CANVAS_CULL_MARGIN_PX,
  REVIEW_CANVAS_EDGE_BOUNDS_MIN_PX,
  REVIEW_CANVAS_MAX_RENDERED_EDGES,
  REVIEW_CANVAS_MAX_RENDERED_NODES,
  REVIEW_CANVAS_MAX_RENDERED_RELATION_EDGES,
  REVIEW_CANVAS_RELATION_EDGE_DASH,
  REVIEW_CANVAS_RELATION_EDGE_OPACITY_VAR,
  reviewRelationKindOpacity,
} from '@/constants/reviewCanvas'
import type { ReviewPriority } from '@/types/generated/bindings'

export function reviewNodeRect(node: ReviewCanvasNode): CanvasRect {
  return { left: node.x, top: node.y, width: node.width, height: node.height }
}

function reviewNodeFullyVisible(rect: CanvasRect, node: ReviewCanvasNode): boolean {
  return node.x >= rect.left && node.y >= rect.top
    && node.x + node.width <= rect.left + rect.width
    && node.y + node.height <= rect.top + rect.height
}

export function visibleReviewNodes(
  nodes: readonly ReviewCanvasNode[], rect: CanvasRect, selectedId: string | null, windowed: boolean,
): readonly ReviewCanvasNode[] {
  if (!windowed) return nodes
  if (rect.width <= 0 || rect.height <= 0) return []
  const culled: CanvasRect = {
    left: rect.left - REVIEW_CANVAS_CULL_MARGIN_PX,
    top: rect.top - REVIEW_CANVAS_CULL_MARGIN_PX,
    width: rect.width + REVIEW_CANVAS_CULL_MARGIN_PX * 2,
    height: rect.height + REVIEW_CANVAS_CULL_MARGIN_PX * 2,
  }
  const kept = nodes.filter((node) => canvasRectIntersects(culled, reviewNodeRect(node)))
  const selected = nodes.find((node) => node.id === selectedId)
  if (kept.length < REVIEW_CANVAS_MAX_RENDERED_NODES) {
    return selected !== undefined && !kept.includes(selected) ? [selected, ...kept] : kept
  }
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
}

export function visibleReviewEdges(layout: ReviewCanvasLayout, rect: CanvasRect): ReviewCanvasLayout['edges'] {
  const center = { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
  const nodes = new Map(layout.nodes.map((node) => [node.id, node]))
  const onscreen = new Set(layout.nodes.filter(node => reviewNodeFullyVisible(rect, node)).map(node => node.id))
  const candidates = layout.edges.flatMap((edge, index) => {
    if (!onscreen.has(edge.parentId) || !onscreen.has(edge.childId)) return []
    const parent = nodes.get(edge.parentId)
    const child = nodes.get(edge.childId)
    if (parent === undefined || child === undefined) return []
    const left = Math.min(parent.x + parent.width / 2, child.x + child.width / 2)
    const parentEdgeY = parent.y + parent.height
    const childEdgeY = child.y - REVIEW_CANVAS_ARROW_GAP_PX
    const top = Math.min(parentEdgeY, childEdgeY)
    const bounds = {
      left,
      top,
      width: Math.max(REVIEW_CANVAS_EDGE_BOUNDS_MIN_PX, Math.abs(child.x + child.width / 2 - (parent.x + parent.width / 2))),
      height: Math.max(REVIEW_CANVAS_EDGE_BOUNDS_MIN_PX, Math.abs(parentEdgeY - childEdgeY)),
    }
    if (!canvasRectIntersects(rect, bounds)) return []
    const distanceX = edge.labelX - center.x
    const distanceY = edge.labelY - center.y
    return [{ edge, index, distance: distanceX * distanceX + distanceY * distanceY }]
  })
  return candidates.sort((left, right) => left.distance - right.distance || left.index - right.index)
    .slice(0, REVIEW_CANVAS_MAX_RENDERED_EDGES).map(({ edge }) => edge)
}

export function visibleReviewRelationEdges(
  layout: ReviewCanvasLayout, rect: CanvasRect, focusId: string | null, activeIds: ReadonlySet<string>,
): ReviewCanvasLayout['relationEdges'] {
  const onscreen = new Set(layout.nodes
    .filter((node) => reviewNodeFullyVisible(rect, node))
    .map((node) => node.id))
  const nodes = new Map(layout.nodes.map((node) => [node.id, node]))
  const focus = nodes.get(focusId ?? '')
  if (focus === undefined) return []
  const focusX = focus.x + focus.width / 2
  const focusY = focus.y + focus.height / 2
  return layout.relationEdges.flatMap((edge, index) => {
    if (!activeIds.has(edge.id) || !onscreen.has(edge.fromId) || !onscreen.has(edge.toId)) return []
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
}

export function reviewGroupLabels(
  layout: ReviewCanvasLayout, cards: ReadonlyMap<string, ReviewCanvasCard>,
  paths: ReadonlyMap<string, string>,
): readonly { id: string; title: string; left: number; top: number; width: number }[] {
  const groups = new Map<string, { id: string; title: string; left: number; top: number; width: number }>()
  for (const node of layout.nodes) {
    const card = cards.get(node.id)
    const fileId = card?.kind === 'section' ? card.fileId : card?.kind === 'file' ? card.file.id : card?.group.nodeIds[0]?.fileId ?? null
    const id = fileId
    if (id === undefined || id === null) continue
    const title = paths.get(id)
    if (title === undefined) continue
    const previous = groups.get(id)
    const left = Math.min(previous?.left ?? node.x, node.x)
    const right = Math.max(previous === undefined ? node.x + node.width : previous.left + previous.width, node.x + node.width)
    groups.set(id, { id, title, left, width: right - left,
      top: Math.min(previous?.top ?? node.y, node.y) })
  }
  return [...groups.values()]
}

export function reviewOverviewPaths(
  nodes: readonly ReviewCanvasNode[], priorities: ReadonlyMap<string, ReviewPriority>,
): readonly { priority: ReviewPriority; path: string }[] {
  const paths = new Map<ReviewPriority, string[]>()
  for (const node of nodes) {
    const priority = priorities.get(node.id)
    if (priority === undefined) throw new RangeError(node.id)
    const segments = paths.get(priority) ?? []
    segments.push(`M ${node.x} ${node.y} h ${node.width} v ${node.height} h ${-node.width} Z`)
    paths.set(priority, segments)
  }
  return [...paths].map(([priority, segments]) => ({ priority, path: segments.join(' ') }))
}

export function reviewRelationEdgeStyle(edge: ReviewCanvasRelationEdge): Record<string, string> {
  return {
    strokeDasharray: REVIEW_CANVAS_RELATION_EDGE_DASH[edge.kind],
    [REVIEW_CANVAS_RELATION_EDGE_OPACITY_VAR]: String(reviewRelationKindOpacity(edge.kind)),
  }
}

export function reviewNodeStyle(node: ReviewCanvasNode): Record<string, string> {
  return { left: `${node.x}px`, top: `${node.y}px`, width: `${node.width}px`, height: `${node.height}px` }
}
