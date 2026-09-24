import { computed } from 'vue'
import type { ComputedRef } from 'vue'

import {
  REVIEW_CANVAS_ARROW_GAP_PX,
  REVIEW_CANVAS_CARD_HEIGHT_PX,
  REVIEW_CANVAS_CARD_WIDTH_PX,
  REVIEW_CANVAS_COLUMN_GAP_PX,
  REVIEW_CANVAS_EDGE_CURVATURE,
  REVIEW_CANVAS_FILE_HEIGHT_PX,
  REVIEW_CANVAS_FILE_WIDTH_PX,
  REVIEW_CANVAS_FOLD_HEIGHT_PX,
  REVIEW_CANVAS_FOLD_WIDTH_PX,
  REVIEW_CANVAS_MAX_RELATION_EDGES,
  REVIEW_CANVAS_PADDING_PX,
  REVIEW_CANVAS_ROW_GAP_PX,
} from '@/constants/reviewCanvas'
import { REVIEW_ROLE_RANK } from '@/constants/reviewOrder'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'
import type {
  ReviewAnalysis,
  ReviewFile,
  ReviewNodeId,
  ReviewPriority,
  ReviewRelation,
  ReviewRelationKind,
  ReviewSection,
  ReviewStackTree,
} from '@/types/generated/bindings'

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

const NO_NODE_SIZE_OVERRIDES: ReviewCanvasNodeSizes = new Map<string, ReviewCanvasNodeSize>()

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

function relationEndpointNodeId(nodeId: ReviewNodeId): string {
  return nodeId.kind === 'file'
    ? reviewCanvasFileNodeId(nodeId.fileId)
    : reviewCanvasSectionNodeId(nodeId.fileId, nodeId.sectionId)
}

function relationSortKey(relation: ReviewCanvasRelationInput): string {
  return `${relation.fromId}${RELATION_SORT_KEY_SEPARATOR}${relation.toId}${RELATION_SORT_KEY_SEPARATOR}${relation.kind}`
}

interface BuiltRelations {
  relations: readonly ReviewCanvasRelationInput[]
  droppedRelationCount: number
  overflowRelationCount: number
}

function buildRelations(relations: readonly ReviewRelation[], nodeIds: ReadonlySet<string>): BuiltRelations {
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
    bucket.sort((left, right) => left.order - right.order || left.id.localeCompare(right.id))
  }
  return children
}

function parentChildEndpoints(parent: ReviewCanvasNode, child: ReviewCanvasNode) {
  return {
    startX: parent.x + parent.width / 2,
    startY: parent.y + parent.height,
    endX: child.x + child.width / 2,
    endY: child.y - REVIEW_CANVAS_ARROW_GAP_PX,
  }
}

function edgePath(parent: ReviewCanvasNode, child: ReviewCanvasNode): string {
  const { startX, startY, endX, endY } = parentChildEndpoints(parent, child)
  const curve = Math.max(REVIEW_CANVAS_ARROW_GAP_PX, (endY - startY) * REVIEW_CANVAS_EDGE_CURVATURE)
  return `M ${startX} ${startY} C ${startX} ${startY + curve} ${endX} ${endY - curve} ${endX} ${endY}`
}

function straightEdgePath(parent: ReviewCanvasNode, child: ReviewCanvasNode): string {
  const { startX, startY, endX, endY } = parentChildEndpoints(parent, child)
  return `M ${startX} ${startY} L ${endX} ${endY}`
}

function relationEdgePath(from: ReviewCanvasNode, to: ReviewCanvasNode): string {
  const startX = from.x + from.width / 2
  const startY = from.y + from.height / 2
  const endX = to.x + to.width / 2
  const endY = to.y + to.height / 2
  return `M ${startX} ${startY} L ${endX} ${endY}`
}

export function computeReviewCanvasLayout(
  inputs: readonly ReviewCanvasNodeInput[],
  relations: readonly ReviewCanvasRelationInput[] = [],
): ReviewCanvasLayout {
  if (inputs.length === 0) return emptyLayout()
  const children = childrenByParent(inputs)
  const byId = new Map(inputs.map((node) => [node.id, node]))
  const depths = new Map<string, number>()
  const order: string[] = []
  const walk = (id: string, depth: number): void => {
    depths.set(id, depth)
    order.push(id)
    for (const child of children.get(id) ?? []) walk(child.id, depth + 1)
  }
  for (const root of children.get(null) ?? []) walk(root.id, root.roleRank)

  const rowHeights = new Map<number, number>()
  for (const id of order) {
    const node = byId.get(id)
    const depth = depths.get(id)
    if (node === undefined || depth === undefined) continue
    rowHeights.set(depth, Math.max(rowHeights.get(depth) ?? 0, node.height))
  }
  const rowTops = new Map<number, number>()
  let top = REVIEW_CANVAS_PADDING_PX
  for (const depth of [...rowHeights.keys()].sort((left, right) => left - right)) {
    rowTops.set(depth, top)
    top += (rowHeights.get(depth) ?? 0) + REVIEW_CANVAS_ROW_GAP_PX
  }

  const positions = new Map<string, number>()
  let cursor = REVIEW_CANVAS_PADDING_PX
  const shift = (id: string, amount: number): void => {
    const current = positions.get(id)
    if (current !== undefined) positions.set(id, current + amount)
    for (const child of children.get(id) ?? []) shift(child.id, amount)
  }
  const place = (id: string): void => {
    const node = byId.get(id)
    if (node === undefined) return
    const kids = children.get(id) ?? []
    if (kids.length === 0) {
      positions.set(id, cursor)
      cursor += node.width + REVIEW_CANVAS_COLUMN_GAP_PX
      return
    }
    const start = cursor
    for (const kid of kids) place(kid.id)
    const firstKid = kids[0]
    const lastKid = kids[kids.length - 1]
    if (firstKid === undefined || lastKid === undefined) return
    const firstX = positions.get(firstKid.id) ?? start
    const lastX = positions.get(lastKid.id) ?? start
    const center = (firstX + lastX + lastKid.width) / 2
    let x = center - node.width / 2
    if (x < start) {
      const amount = start - x
      shift(id, amount)
      x = start
      cursor += amount
    }
    positions.set(id, x)
    cursor = Math.max(cursor, x + node.width + REVIEW_CANVAS_COLUMN_GAP_PX)
  }
  for (const root of children.get(null) ?? []) place(root.id)

  const nodes: ReviewCanvasNode[] = []
  let width = 0
  let height = 0
  for (const id of order) {
    const node = byId.get(id)
    const depth = depths.get(id)
    if (node === undefined || depth === undefined) continue
    const x = positions.get(id) ?? REVIEW_CANVAS_PADDING_PX
    const y = rowTops.get(depth) ?? REVIEW_CANVAS_PADDING_PX
    nodes.push({ ...node, depth, x, y })
    width = Math.max(width, x + node.width + REVIEW_CANVAS_PADDING_PX)
    height = Math.max(height, y + node.height + REVIEW_CANVAS_PADDING_PX)
  }

  const placed = new Map(nodes.map((node) => [node.id, node]))
  const edges: ReviewCanvasEdge[] = []
  for (const node of nodes) {
    if (node.parentId === null) continue
    const parent = placed.get(node.parentId)
    if (parent === undefined) continue
    edges.push({
      id: `${parent.id}->${node.id}`,
      parentId: parent.id,
      childId: node.id,
      path: edgePath(parent, node),
      straightPath: straightEdgePath(parent, node),
    })
  }

  const relationEdges: ReviewCanvasRelationEdge[] = []
  for (const relation of relations) {
    const from = placed.get(relation.fromId)
    const to = placed.get(relation.toId)
    if (from === undefined || to === undefined) continue
    relationEdges.push({
      id: relation.id,
      fromId: relation.fromId,
      toId: relation.toId,
      kind: relation.kind,
      path: relationEdgePath(from, to),
    })
  }

  return { nodes, edges, relationEdges, width, height }
}

function sectionParents(file: ReviewFile): Map<string, string> {
  const parents = new Map<string, string>()
  for (const branch of file.sectionTree?.branches ?? []) parents.set(branch.childId, branch.parentId)
  return parents
}

function sectionOrders(file: ReviewFile): Map<string, number> {
  const orders = new Map<string, number>()
  for (const branch of file.sectionTree?.branches ?? []) orders.set(branch.childId, branch.order)
  return orders
}

function fileTreeParents(fileTree: readonly ReviewStackTree[]): Map<string, string> {
  const parents = new Map<string, string>()
  for (const stackTree of fileTree) {
    for (const branch of stackTree.tree.branches) parents.set(branch.childId, branch.parentId)
  }
  return parents
}

function fileTreeOrders(fileTree: readonly ReviewStackTree[]): Map<string, number> {
  const orders = new Map<string, number>()
  for (const stackTree of fileTree) {
    for (const branch of stackTree.tree.branches) orders.set(branch.childId, branch.order)
  }
  return orders
}

export function buildReviewConstellation(
  analysis: ReviewAnalysis | null,
  visibleFiles: readonly ReviewFile[],
  visibleSections: ReadonlyMap<string, readonly ReviewSection[]>,
  foldGroups: readonly ReviewFoldGroup[],
  selectedStackId: string | null,
  nodeSizes: ReviewCanvasNodeSizes = NO_NODE_SIZE_OVERRIDES,
): ReviewConstellation {
  const sizeOf = (id: string, width: number, height: number): ReviewCanvasNodeSize => nodeSizes.get(id) ?? { width, height }
  const nodes: ReviewCanvasNodeInput[] = []
  const cards = new Map<string, ReviewCanvasCard>()
  const steps: string[] = []
  const fileNodeIds: string[] = []
  if (analysis === null) {
    return { nodes, cards, steps, fileNodeIds, relations: [], droppedRelationCount: 0, overflowRelationCount: 0 }
  }

  const stackFileIds = selectedStackId === null
    ? null
    : new Set(analysis.stacks.find((stack) => stack.id === selectedStackId)?.fileIds ?? [])
  const files = stackFileIds === null ? visibleFiles : visibleFiles.filter((file) => stackFileIds.has(file.id))
  const fileIds = new Set(files.map((file) => file.id))
  const fileParents = fileTreeParents(analysis.fileTree)
  const fileOrders = fileTreeOrders(analysis.fileTree)

  files.forEach((file, index) => {
    const id = reviewCanvasFileNodeId(file.id)
    const parentFileId = fileParents.get(file.id)
    const parentId = parentFileId !== undefined && fileIds.has(parentFileId)
      ? reviewCanvasFileNodeId(parentFileId)
      : null
    nodes.push({
      id,
      parentId,
      order: fileOrders.get(file.id) ?? index,
      kind: 'file',
      roleRank: REVIEW_ROLE_RANK[file.ranking.role],
      ...sizeOf(id, REVIEW_CANVAS_FILE_WIDTH_PX, REVIEW_CANVAS_FILE_HEIGHT_PX),
    })
    cards.set(id, { kind: 'file', id, file })
    fileNodeIds.push(id)

    const sections = visibleSections.get(file.id) ?? []
    const visibleSectionIds = new Set(sections.map((section) => section.id))
    const parents = sectionParents(file)
    const orders = sectionOrders(file)
    sections.forEach((section, sectionIndex) => {
      const sectionNodeId = reviewCanvasSectionNodeId(file.id, section.id)
      const parentSectionId = parents.get(section.id)
      const parentId = parentSectionId !== undefined && visibleSectionIds.has(parentSectionId)
        ? reviewCanvasSectionNodeId(file.id, parentSectionId)
        : id
      nodes.push({
        id: sectionNodeId,
        parentId,
        order: orders.get(section.id) ?? sectionIndex,
        kind: 'section',
        roleRank: REVIEW_ROLE_RANK[section.ranking.role],
        ...sizeOf(sectionNodeId, REVIEW_CANVAS_CARD_WIDTH_PX, REVIEW_CANVAS_CARD_HEIGHT_PX),
      })
      cards.set(sectionNodeId, { kind: 'section', id: sectionNodeId, fileId: file.id, section })
      steps.push(sectionNodeId)
    })
  })

  foldGroups.forEach((group, index) => {
    const id = reviewCanvasFoldNodeId(group.id)
    const attachesToFile = fileIds.has(group.parentId)
    if (!attachesToFile && stackFileIds !== null && group.parentId !== selectedStackId) return
    const firstNode = group.nodeIds[0]
    const previewTitle = firstNode === undefined
      ? null
      : firstNode.kind === 'file'
        ? analysis.files.find((file) => file.id === firstNode.fileId)?.path ?? null
        : analysis.files.find((file) => file.id === firstNode.fileId)?.sectionTree?.sections
          .find((section) => section.id === firstNode.sectionId)?.title ?? null
    nodes.push({
      id,
      parentId: attachesToFile ? reviewCanvasFileNodeId(group.parentId) : null,
      order: attachesToFile ? Number.MAX_SAFE_INTEGER - index : files.length + index,
      kind: 'fold',
      roleRank: REVIEW_ROLE_RANK.isolated,
      ...sizeOf(id, REVIEW_CANVAS_FOLD_WIDTH_PX, REVIEW_CANVAS_FOLD_HEIGHT_PX),
    })
    cards.set(id, { kind: 'fold', id, group, previewTitle })
  })

  const { relations, droppedRelationCount, overflowRelationCount } = buildRelations(
    analysis.relations,
    new Set(nodes.map((node) => node.id)),
  )

  return { nodes, cards, steps, fileNodeIds, relations, droppedRelationCount, overflowRelationCount }
}

export interface ReviewConstellationView {
  constellation: ComputedRef<ReviewConstellation>
  layout: ComputedRef<ReviewCanvasLayout>
}

export function useReviewConstellationLayout(
  analysis: () => ReviewAnalysis | null,
  visibleFiles: () => readonly ReviewFile[],
  visibleSections: () => ReadonlyMap<string, readonly ReviewSection[]>,
  foldGroups: () => readonly ReviewFoldGroup[],
  selectedStackId: () => string | null,
  nodeSizes: () => ReviewCanvasNodeSizes = () => NO_NODE_SIZE_OVERRIDES,
): ReviewConstellationView {
  const constellation = computed(() => buildReviewConstellation(
    analysis(),
    visibleFiles(),
    visibleSections(),
    foldGroups(),
    selectedStackId(),
    nodeSizes(),
  ))
  return {
    constellation,
    layout: computed(() => computeReviewCanvasLayout(constellation.value.nodes, constellation.value.relations)),
  }
}
