import { computed } from 'vue'
import type { ComputedRef } from 'vue'

import {
  REVIEW_CANVAS_ARROW_GAP_PX,
  REVIEW_CANVAS_CARD_HEIGHT_PX,
  REVIEW_CANVAS_CARD_WIDTH_PX,
  REVIEW_CANVAS_COLUMN_GAP_PX,
  REVIEW_CANVAS_FILE_HEIGHT_PX,
  REVIEW_CANVAS_FILE_WIDTH_PX,
  REVIEW_CANVAS_FOLD_HEIGHT_PX,
  REVIEW_CANVAS_FOLD_WIDTH_PX,
  REVIEW_CANVAS_LAYOUT_ASPECT_RATIO,
  REVIEW_CANVAS_MAX_RELATION_EDGES,
  REVIEW_CANVAS_MIN_COLUMN_HEIGHT_PX,
  REVIEW_CANVAS_PADDING_PX,
  REVIEW_CANVAS_ROW_GAP_PX,
} from '@/constants/reviewCanvas'
import { REVIEW_ROLE_RANK } from '@/constants/reviewOrder'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'
import type {
  ReviewAnalysis,
  ReviewBranch,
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
  stackId?: string
  stackOrder?: number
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
    bucket.sort((left, right) => (left.stackOrder ?? 0) - (right.stackOrder ?? 0)
      || left.order - right.order || left.id.localeCompare(right.id))
  }
  return children
}

function treeOrder(inputs: readonly ReviewCanvasNodeInput[]): ReviewCanvasNode[] {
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

function treeEdgePath(
  parent: ReviewCanvasNode,
  child: ReviewCanvasNode,
  columnRights: ReadonlyMap<string, number>,
  stackTop: number,
): string {
  const startX = parent.x + parent.width
  const startY = parent.y + parent.height / 2
  const endX = child.x + child.width + REVIEW_CANVAS_ARROW_GAP_PX
  const endY = child.y + child.height / 2
  const startGutter = (columnRights.get(parent.id) ?? startX) + REVIEW_CANVAS_COLUMN_GAP_PX / 2
  const endGutter = (columnRights.get(child.id) ?? endX) + REVIEW_CANVAS_COLUMN_GAP_PX / 2
  if (parent.x === child.x) {
    return `M ${startX} ${startY} H ${startGutter} V ${endY} H ${endX}`
  }
  const topGutter = stackTop - REVIEW_CANVAS_ROW_GAP_PX / 2
  return `M ${startX} ${startY} H ${startGutter} V ${topGutter} H ${endGutter} V ${endY} H ${endX}`
}

function relationEdgePath(
  from: ReviewCanvasNode,
  to: ReviewCanvasNode,
  columnRights: ReadonlyMap<string, number>,
  stackTops: ReadonlyMap<string, number>,
): string {
  const gutterOf = (node: ReviewCanvasNode): number => {
    const right = columnRights.get(node.id)
    if (right === undefined) throw new RangeError(node.id)
    return right + REVIEW_CANVAS_COLUMN_GAP_PX / 2
  }
  const topOf = (node: ReviewCanvasNode): number => {
    const top = stackTops.get(node.id)
    if (top === undefined) throw new RangeError(node.id)
    return top - REVIEW_CANVAS_ROW_GAP_PX / 2
  }
  const startX = from.x + from.width
  const startY = from.y + from.height / 2
  const endX = to.x + to.width
  const endY = to.y + to.height / 2
  const startGutter = gutterOf(from)
  const endGutter = gutterOf(to)
  const startTop = topOf(from)
  const endTop = topOf(to)
  const outside = REVIEW_CANVAS_PADDING_PX / 2
  const bridge = startTop === endTop
    ? `H ${endGutter}`
    : `H ${outside} V ${endTop} H ${endGutter}`
  return `M ${startX} ${startY} H ${startGutter} V ${startTop} ${bridge} V ${endY} H ${endX}`
}

export function computeReviewCanvasLayout(
  inputs: readonly ReviewCanvasNodeInput[],
  relations: readonly ReviewCanvasRelationInput[] = [],
): ReviewCanvasLayout {
  if (inputs.length === 0) return emptyLayout()
  const groups = new Map<string, ReviewCanvasNode[]>()
  for (const node of treeOrder(inputs)) {
    const key = node.stackId ?? ''
    const group = groups.get(key)
    if (group === undefined) groups.set(key, [node])
    else group.push(node)
  }
  const clusters = [...groups.values()].map((nodes) => {
    const columnWidth = Math.max(...nodes.map((node) => node.width))
    const area = nodes.reduce((total, node) => total
      + (columnWidth + REVIEW_CANVAS_COLUMN_GAP_PX) * (node.height + REVIEW_CANVAS_ROW_GAP_PX), 0)
    const columnHeight = Math.max(
      REVIEW_CANVAS_MIN_COLUMN_HEIGHT_PX,
      Math.max(...nodes.map((node) => node.height)),
      Math.sqrt(area / REVIEW_CANVAS_LAYOUT_ASPECT_RATIO),
    )
    let x = 0
    let y = 0
    let height = 0
    for (const node of nodes) {
      if (y > 0 && y + node.height > columnHeight) {
        x += columnWidth + REVIEW_CANVAS_COLUMN_GAP_PX
        y = 0
      }
      node.x = x
      node.y = y
      height = Math.max(height, y + node.height)
      y += node.height + REVIEW_CANVAS_ROW_GAP_PX
    }
    return { nodes, width: x + columnWidth, height, columnWidth }
  })
  const area = clusters.reduce((total, cluster) => total
    + (cluster.width + REVIEW_CANVAS_COLUMN_GAP_PX) * (cluster.height + REVIEW_CANVAS_ROW_GAP_PX), 0)
  const rowWidth = Math.max(
    ...clusters.map((cluster) => cluster.width),
    Math.sqrt(area * REVIEW_CANVAS_LAYOUT_ASPECT_RATIO),
  )
  const nodes: ReviewCanvasNode[] = []
  const stackTops = new Map<string, number>()
  const columnRights = new Map<string, number>()
  let x = REVIEW_CANVAS_PADDING_PX
  let y = REVIEW_CANVAS_PADDING_PX
  let rowHeight = 0
  let width = 0
  let height = 0
  for (const cluster of clusters) {
    if (x > REVIEW_CANVAS_PADDING_PX && x + cluster.width > rowWidth + REVIEW_CANVAS_PADDING_PX) {
      x = REVIEW_CANVAS_PADDING_PX
      y += rowHeight + REVIEW_CANVAS_ROW_GAP_PX
      rowHeight = 0
    }
    for (const node of cluster.nodes) {
      node.x += x
      node.y += y
      nodes.push(node)
      stackTops.set(node.id, y)
      columnRights.set(node.id, node.x + cluster.columnWidth)
    }
    width = Math.max(width, x + cluster.width + REVIEW_CANVAS_PADDING_PX)
    height = Math.max(height, y + cluster.height + REVIEW_CANVAS_PADDING_PX)
    rowHeight = Math.max(rowHeight, cluster.height)
    x += cluster.width + REVIEW_CANVAS_COLUMN_GAP_PX
  }

  const placed = new Map(nodes.map((node) => [node.id, node]))
  const edges: ReviewCanvasEdge[] = []
  for (const node of nodes) {
    if (node.parentId === null) continue
    const parent = placed.get(node.parentId)
    if (parent === undefined) continue
    const path = treeEdgePath(parent, node, columnRights, stackTops.get(node.id) ?? node.y)
    edges.push({
      id: `${parent.id}->${node.id}`,
      parentId: parent.id,
      childId: node.id,
      path,
      straightPath: path,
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
      path: relationEdgePath(from, to, columnRights, stackTops),
    })
  }

  return { nodes, edges, relationEdges, width, height }
}

function sectionParents(file: ReviewFile): Map<string, string> {
  const parents = new Map<string, string>()
  for (const branch of file.sectionTree?.branches ?? []) parents.set(branch.childId, branch.parentId)
  return parents
}

function fileTreeParents(fileTree: readonly ReviewStackTree[]): Map<string, string> {
  const parents = new Map<string, string>()
  for (const stackTree of fileTree) {
    for (const branch of stackTree.tree.branches) parents.set(branch.childId, branch.parentId)
  }
  return parents
}

function nearestVisibleParentId(
  id: string,
  parents: ReadonlyMap<string, string>,
  visible: ReadonlySet<string>,
): string | undefined {
  let parentId = parents.get(id)
  const visited = new Set([id])
  while (parentId !== undefined) {
    if (visited.has(parentId)) throw new RangeError(id)
    if (visible.has(parentId)) return parentId
    visited.add(parentId)
    parentId = parents.get(parentId)
  }
  return undefined
}

function orderedReviewTree<T extends Pick<ReviewFile, 'id' | 'ranking'>>(
  nodes: readonly T[],
  branches: readonly ReviewBranch[],
): T[] {
  const known = new Set(nodes.map((node) => node.id))
  const branchByChild = new Map(branches.map((branch) => [branch.childId, branch]))
  const children = new Map<string | null, T[]>()
  for (const node of nodes) {
    const branch = branchByChild.get(node.id)
    const parentId = branch !== undefined && known.has(branch.parentId) ? branch.parentId : null
    const bucket = children.get(parentId)
    if (bucket === undefined) children.set(parentId, [node])
    else bucket.push(node)
  }
  for (const [parentId, bucket] of children) {
    const orderOf = (node: T): number => {
      if (parentId === null) return node.ranking.orderRank
      const branch = branchByChild.get(node.id)
      if (branch === undefined) throw new RangeError(node.id)
      return branch.order
    }
    bucket.sort((left, right) => orderOf(left) - orderOf(right) || left.id.localeCompare(right.id))
  }
  const ordered: T[] = []
  const visit = (node: T): void => {
    ordered.push(node)
    for (const child of children.get(node.id) ?? []) visit(child)
  }
  for (const root of children.get(null) ?? []) visit(root)
  return ordered
}

function fullTreeNodeOrders(analysis: ReviewAnalysis): ReadonlyMap<string, number> {
  const orders = new Map<string, number>()
  const fileBranches = analysis.fileTree.flatMap((stack) => stack.tree.branches)
  for (const file of orderedReviewTree(analysis.files, fileBranches)) {
    orders.set(reviewCanvasFileNodeId(file.id), orders.size)
    const sections = orderedReviewTree(file.sectionTree?.sections ?? [], file.sectionTree?.branches ?? [])
    for (const section of sections) {
      orders.set(reviewCanvasSectionNodeId(file.id, section.id), orders.size)
    }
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
  const nodeOrders = fullTreeNodeOrders(analysis)
  const orderOf = (id: string): number => {
    const order = nodeOrders.get(id)
    if (order === undefined) throw new RangeError(id)
    return order
  }
  const fileStacks = new Map(analysis.stacks.flatMap((stack, stackOrder) =>
    stack.fileIds.map((fileId) => [fileId, { stackId: stack.id, stackOrder }] as const)))
  const stackOf = (fileId: string) => fileStacks.get(fileId)
    ?? { stackId: reviewCanvasFileNodeId(fileId), stackOrder: analysis.stacks.length }

  files.forEach((file) => {
    const id = reviewCanvasFileNodeId(file.id)
    const parentFileId = nearestVisibleParentId(file.id, fileParents, fileIds)
    const parentId = parentFileId !== undefined && fileIds.has(parentFileId)
      && stackOf(parentFileId).stackId === stackOf(file.id).stackId
      ? reviewCanvasFileNodeId(parentFileId)
      : null
    nodes.push({
      id,
      parentId,
      order: orderOf(id),
      ...stackOf(file.id),
      kind: 'file',
      roleRank: REVIEW_ROLE_RANK[file.ranking.role],
      ...sizeOf(id, REVIEW_CANVAS_FILE_WIDTH_PX, REVIEW_CANVAS_FILE_HEIGHT_PX),
    })
    cards.set(id, { kind: 'file', id, file })

    const sections = visibleSections.get(file.id) ?? []
    const visibleSectionIds = new Set(sections.map((section) => section.id))
    const parents = sectionParents(file)
    sections.forEach((section) => {
      const sectionNodeId = reviewCanvasSectionNodeId(file.id, section.id)
      const parentSectionId = nearestVisibleParentId(section.id, parents, visibleSectionIds)
      const parentId = parentSectionId !== undefined && visibleSectionIds.has(parentSectionId)
        ? reviewCanvasSectionNodeId(file.id, parentSectionId)
        : id
      nodes.push({
        id: sectionNodeId,
        parentId,
        order: orderOf(sectionNodeId),
        ...stackOf(file.id),
        kind: 'section',
        roleRank: REVIEW_ROLE_RANK[section.ranking.role],
        ...sizeOf(sectionNodeId, REVIEW_CANVAS_CARD_WIDTH_PX, REVIEW_CANVAS_CARD_HEIGHT_PX),
      })
      cards.set(sectionNodeId, { kind: 'section', id: sectionNodeId, fileId: file.id, section })
    })
  })

  foldGroups.forEach((group) => {
    const id = reviewCanvasFoldNodeId(group.id)
    const attachesToFile = fileIds.has(group.parentId)
    if (!attachesToFile && stackFileIds !== null && group.parentId !== selectedStackId) return
    const groupStack = attachesToFile ? stackOf(group.parentId) : {
      stackId: group.parentId,
      stackOrder: analysis.stacks.findIndex((stack) => stack.id === group.parentId),
    }
    const firstNode = group.nodeIds[0]
    if (firstNode === undefined) throw new RangeError(group.id)
    const previewTitle = firstNode.kind === 'file'
      ? analysis.files.find((file) => file.id === firstNode.fileId)?.path ?? null
      : analysis.files.find((file) => file.id === firstNode.fileId)?.sectionTree?.sections
        .find((section) => section.id === firstNode.sectionId)?.title ?? null
    nodes.push({
      id,
      parentId: attachesToFile ? reviewCanvasFileNodeId(group.parentId) : null,
      order: Math.min(...group.nodeIds.map((node) => orderOf(relationEndpointNodeId(node)))),
      ...groupStack,
      kind: 'fold',
      roleRank: REVIEW_ROLE_RANK.isolated,
      ...sizeOf(id, REVIEW_CANVAS_FOLD_WIDTH_PX, REVIEW_CANVAS_FOLD_HEIGHT_PX),
    })
    cards.set(id, { kind: 'fold', id, group, previewTitle })
  })

  const ordered = treeOrder(nodes)
  steps.push(...ordered.filter((node) => node.kind === 'section').map((node) => node.id))
  fileNodeIds.push(...ordered.filter((node) => node.kind === 'file').map((node) => node.id))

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
