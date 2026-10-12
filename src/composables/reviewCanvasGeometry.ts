import { REVIEW_CANVAS_ARROW_GAP_PX, REVIEW_CANVAS_COLUMN_GAP_PX, REVIEW_CANVAS_EDGE_LABEL_CHAR_WIDTH_PX, REVIEW_CANVAS_EDGE_LABEL_PADDING_PX, REVIEW_CANVAS_MAX_RELATION_EDGES, REVIEW_CANVAS_PADDING_PX, REVIEW_CANVAS_ROW_GAP_PX } from '@/constants/reviewCanvas';
import type { ReviewFoldGroup } from '@/composables/useReviewDensity';
import type { ReviewFile, ReviewNodeId, ReviewPriority, ReviewRelation, ReviewRelationKind, ReviewSection } from '@/types/generated/bindings';


export interface ReviewCanvasMinimapNode {
  id: string
  x: number
  y: number
  width: number
  height: number
  priority: ReviewPriority
}

export type ReviewCanvasNodeKind = 'file' | 'section' | 'fold'

export interface ReviewCanvasNodeInput {
  id: string
  parentId: string | null
  order: number
  kind: ReviewCanvasNodeKind
  width: number
  height: number
  roleRank: number
  stackId?: string
  stackOrder?: number
  explanation?: string
  sourceOrder?: number
}

export interface ReviewCanvasNode extends ReviewCanvasNodeInput {
  depth: number
  x: number
  y: number
}

export interface ReviewCanvasEdge {
  id: string
  parentId: string
  childId: string
  path: string
  straightPath: string
  explanation: string | null
  labelX: number
  labelY: number
  labelWidth: number
}

export interface ReviewCanvasRelationInput {
  id: string
  fromId: string
  toId: string
  kind: ReviewRelationKind
}

export interface ReviewCanvasRelationEdge {
  id: string
  fromId: string
  toId: string
  kind: ReviewRelationKind
  path: string
}

export interface ReviewCanvasNodeSize {
  width: number
  height: number
}

export type ReviewCanvasNodeSizes = ReadonlyMap<string, ReviewCanvasNodeSize>

export const NO_NODE_SIZE_OVERRIDES: ReviewCanvasNodeSizes = new Map<string, ReviewCanvasNodeSize>()

export interface ReviewCanvasLayout {
  nodes: readonly ReviewCanvasNode[]
  edges: readonly ReviewCanvasEdge[]
  relationEdges: readonly ReviewCanvasRelationEdge[]
  width: number
  height: number
}

export interface ReviewCanvasFileCard {
  kind: 'file'
  id: string
  file: ReviewFile
}

export interface ReviewCanvasSectionCard {
  kind: 'section'
  id: string
  fileId: string
  section: ReviewSection
}

export interface ReviewCanvasFoldCard {
  kind: 'fold'
  id: string
  group: ReviewFoldGroup
  previewTitle: string | null
}

export type ReviewCanvasCard = ReviewCanvasFileCard | ReviewCanvasSectionCard | ReviewCanvasFoldCard

export interface ReviewConstellation {
  nodes: readonly ReviewCanvasNodeInput[]
  cards: ReadonlyMap<string, ReviewCanvasCard>
  steps: readonly string[]
  fileNodeIds: readonly string[]
  relations: readonly ReviewCanvasRelationInput[]
  droppedRelationCount: number
  overflowRelationCount: number
}

export function reviewCanvasFileNodeId(fileId: string): string {
  return `file:${fileId}`
}

export function reviewCanvasSectionNodeId(fileId: string, sectionId: string): string {
  return `section:${fileId}:${sectionId}`
}

export function reviewCanvasFoldNodeId(groupId: string): string {
  return `fold:${groupId}`
}

const RELATION_SORT_KEY_SEPARATOR = '\x1f'

export function relationEndpointNodeId(nodeId: ReviewNodeId): string {
  return nodeId.kind === 'file'
    ? reviewCanvasFileNodeId(nodeId.fileId)
    : reviewCanvasSectionNodeId(nodeId.fileId, nodeId.sectionId)
}

function relationSortKey(relation: ReviewCanvasRelationInput): string {
  return `${relation.fromId}${RELATION_SORT_KEY_SEPARATOR}${relation.toId}${RELATION_SORT_KEY_SEPARATOR}${relation.kind}`
}

export function earliestChangedLine(section: ReviewSection): number {
  let earliest = Number.POSITIVE_INFINITY
  for (const range of section.changedLineRanges) {
    if (range.lineStart < earliest) earliest = range.lineStart
  }
  return earliest
}

interface BuiltRelations {
  relations: readonly ReviewCanvasRelationInput[]
  droppedRelationCount: number
  overflowRelationCount: number
}

export function buildRelations(relations: readonly ReviewRelation[], nodeIds: ReadonlySet<string>): BuiltRelations {
  let droppedRelationCount = 0
  const survivors: ReviewCanvasRelationInput[] = []
  for (const relation of relations) {
    const fromId = relationEndpointNodeId(relation.fromNodeId)
    const toId = relationEndpointNodeId(relation.toNodeId)
    if (!nodeIds.has(fromId) || !nodeIds.has(toId)) {
      droppedRelationCount += 1
      continue
    }
    survivors.push({ id: `relation:${fromId}->${toId}:${relation.kind}`, fromId, toId, kind: relation.kind })
  }
  survivors.sort((left, right) => relationSortKey(left).localeCompare(relationSortKey(right)))
  const overflowRelationCount = Math.max(0, survivors.length - REVIEW_CANVAS_MAX_RELATION_EDGES)
  const bounded = overflowRelationCount > 0 ? survivors.slice(0, REVIEW_CANVAS_MAX_RELATION_EDGES) : survivors
  return { relations: bounded, droppedRelationCount, overflowRelationCount }
}

function emptyLayout(): ReviewCanvasLayout {
  return { nodes: [], edges: [], relationEdges: [], width: 0, height: 0 }
}

function childrenByParent(nodes: readonly ReviewCanvasNodeInput[]): Map<string | null, ReviewCanvasNodeInput[]> {
  const known = new Set(nodes.map((node) => node.id))
  const children = new Map<string | null, ReviewCanvasNodeInput[]>()
  for (const node of nodes) {
    const parentId = node.parentId !== null && known.has(node.parentId) ? node.parentId : null
    const bucket = children.get(parentId)
    if (bucket === undefined) children.set(parentId, [node])
    else bucket.push(node)
  }
  for (const bucket of children.values()) {
    bucket.sort((left, right) => (left.stackOrder ?? 0) - (right.stackOrder ?? 0)
      || left.order - right.order || left.id.localeCompare(right.id))
  }
  return children
}

export function treeOrder(inputs: readonly ReviewCanvasNodeInput[]): ReviewCanvasNode[] {
  const children = childrenByParent(inputs)
  const ordered: ReviewCanvasNode[] = []
  const visited = new Set<string>()
  const walk = (node: ReviewCanvasNodeInput, depth: number): void => {
    if (visited.has(node.id)) return
    visited.add(node.id)
    ordered.push({ ...node, depth, x: 0, y: 0 })
    for (const child of children.get(node.id) ?? []) walk(child, depth + 1)
  }
  for (const root of children.get(null) ?? []) walk(root, 0)
  return ordered
}

function treeEdgePath(parent: ReviewCanvasNode, child: ReviewCanvasNode): string {
  const startX = parent.x + parent.width / 2
  const endX = child.x + child.width / 2
  const startY = parent.y + parent.height
  const endY = child.y - REVIEW_CANVAS_ARROW_GAP_PX
  const middleY = (startY + endY) / 2
  return `M ${startX} ${startY} V ${middleY} H ${endX} V ${endY}`
}

function relationEdgePath(from: ReviewCanvasNode, to: ReviewCanvasNode, nodes: readonly ReviewCanvasNode[]): string {
  const fromX = from.x + from.width / 2
  const toX = to.x + to.width / 2
  if (from.depth === to.depth) {
    const laneY = Math.min(...nodes.filter(node => node.depth === from.depth).map(node => node.y)) - REVIEW_CANVAS_ARROW_GAP_PX
    return `M ${fromX} ${from.y} V ${laneY} H ${toX} V ${to.y}`
  }
  const movingDown = from.y < to.y
  const fromY = movingDown ? from.y + from.height : from.y
  const toY = movingDown ? to.y : to.y + to.height
  const middleY = (fromY + toY) / 2
  return `M ${fromX} ${fromY} V ${middleY} H ${toX} V ${toY}`
}

function layoutEdges(nodes: readonly ReviewCanvasNode[], relations: readonly ReviewCanvasRelationInput[]) {
  const placed = new Map(nodes.map((node) => [node.id, node]))
  const edges: ReviewCanvasEdge[] = []
  for (const node of nodes) {
    if (node.parentId === null) continue
    const parent = placed.get(node.parentId)
    if (parent === undefined) throw new RangeError(node.parentId)
    const path = treeEdgePath(parent, node)
    edges.push({
      id: `${parent.id}->${node.id}`, parentId: parent.id, childId: node.id,
      path, straightPath: path, explanation: node.explanation ?? null,
      labelX: node.x + node.width / 2,
      labelY: (parent.y + parent.height + node.y) / 2,
      labelWidth: node.explanation === undefined ? 0
        : node.explanation.length * REVIEW_CANVAS_EDGE_LABEL_CHAR_WIDTH_PX + REVIEW_CANVAS_EDGE_LABEL_PADDING_PX * 2,
    })
  }
  const relationEdges: ReviewCanvasRelationEdge[] = []
  for (const relation of relations) {
    const from = placed.get(relation.fromId)
    const to = placed.get(relation.toId)
    if (from === undefined || to === undefined) continue
    relationEdges.push({ ...relation, path: relationEdgePath(from, to, nodes) })
  }
  return { edges, relationEdges }
}

export function computeReviewCanvasLayout(
  inputs: readonly ReviewCanvasNodeInput[],
  relations: readonly ReviewCanvasRelationInput[] = [],
): ReviewCanvasLayout {
  if (inputs.length === 0) return emptyLayout()
  const ordered = treeOrder(inputs)
  if (ordered.length !== inputs.length) throw new RangeError('review-tree')
  const children = childrenByParent(inputs)
  const byId = new Map(ordered.map((node) => [node.id, node]))
  const spans = new Map<string, number>()
  const slotWidth = Math.max(...inputs.map((node) => node.width))
  const measure = (node: ReviewCanvasNodeInput): number => {
    const descendants = children.get(node.id) ?? []
    const childrenWidth = descendants.reduce((total, child) => total + measure(child), 0)
      + Math.max(0, descendants.length - 1) * REVIEW_CANVAS_COLUMN_GAP_PX
    const span = Math.max(slotWidth, childrenWidth)
    spans.set(node.id, span)
    return span
  }
  const roots = children.get(null) ?? []
  for (const root of roots) measure(root)
  const levelHeights = new Map<number, number>()
  for (const node of ordered) levelHeights.set(node.depth, Math.max(levelHeights.get(node.depth) ?? 0, node.height))
  const levelTops = new Map<number, number>()
  let height = REVIEW_CANVAS_PADDING_PX
  for (let depth = 0; depth <= Math.max(...levelHeights.keys()); depth += 1) {
    const levelHeight = levelHeights.get(depth)
    if (levelHeight === undefined) throw new RangeError(String(depth))
    levelTops.set(depth, height)
    height += levelHeight
    if (depth < levelHeights.size - 1) height += REVIEW_CANVAS_ROW_GAP_PX
  }
  const spanOf = (id: string): number => {
    const span = spans.get(id)
    if (span === undefined) throw new RangeError(id)
    return span
  }
  const place = (input: ReviewCanvasNodeInput, left: number): void => {
    const node = byId.get(input.id)
    if (node === undefined) throw new RangeError(input.id)
    const top = levelTops.get(node.depth)
    if (top === undefined) throw new RangeError(node.id)
    node.y = top
    const descendants = children.get(node.id) ?? []
    const childrenWidth = descendants.reduce((total, child) => total + spanOf(child.id), 0)
      + Math.max(0, descendants.length - 1) * REVIEW_CANVAS_COLUMN_GAP_PX
    let childLeft = left + (spanOf(node.id) - childrenWidth) / 2
    for (const child of descendants) {
      place(child, childLeft)
      childLeft += spanOf(child.id) + REVIEW_CANVAS_COLUMN_GAP_PX
    }
    const centers = descendants.map((child) => {
      const placed = byId.get(child.id)
      if (placed === undefined) throw new RangeError(child.id)
      return placed.x + placed.width / 2
    })
    const center = centers.length === 0 ? left + spanOf(node.id) / 2
      : (Math.min(...centers) + Math.max(...centers)) / 2
    node.x = center - node.width / 2
  }
  let left = REVIEW_CANVAS_PADDING_PX
  for (const root of roots) {
    place(root, left)
    left += spanOf(root.id) + REVIEW_CANVAS_COLUMN_GAP_PX
  }
  return {
    nodes: ordered, ...layoutEdges(ordered, relations),
    width: left - REVIEW_CANVAS_COLUMN_GAP_PX + REVIEW_CANVAS_PADDING_PX,
    height: height + REVIEW_CANVAS_PADDING_PX,
  }
}

export function computeReviewSourceLayout(
  inputs: readonly ReviewCanvasNodeInput[], steps: readonly string[] = [],
): ReviewCanvasLayout {
  if (inputs.length === 0) return emptyLayout()
  let y = REVIEW_CANVAS_PADDING_PX
  const stepOrder = new Map(steps.map((id, index) => [id, index]))
  const nodes = [...inputs].sort((left, right) => {
    const leftStep = stepOrder.get(left.id) ?? Number.POSITIVE_INFINITY
    const rightStep = stepOrder.get(right.id) ?? Number.POSITIVE_INFINITY
    return leftStep === rightStep
      ? (left.sourceOrder ?? left.order) - (right.sourceOrder ?? right.order)
      : leftStep - rightStep
  })
    .map((node) => {
      const placed = { ...node, depth: 0, x: REVIEW_CANVAS_PADDING_PX, y }
      y += node.height + REVIEW_CANVAS_ROW_GAP_PX
      return placed
    })
  return {
    nodes, edges: [], relationEdges: [],
    width: Math.max(...nodes.map((node) => node.width)) + REVIEW_CANVAS_PADDING_PX * 2,
    height: y - REVIEW_CANVAS_ROW_GAP_PX + REVIEW_CANVAS_PADDING_PX,
  }
}
