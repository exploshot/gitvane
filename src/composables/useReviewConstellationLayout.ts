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
  REVIEW_CANVAS_MAX_RELATION_EDGES,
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

function treeEdgePath(parent: ReviewCanvasNode, child: ReviewCanvasNode): string {
  const startX = parent.x + parent.width / 2
  const endX = child.x + child.width / 2
  const endY = child.y + child.height + REVIEW_CANVAS_ARROW_GAP_PX
  const middleY = (parent.y + endY) / 2
  return `M ${startX} ${parent.y} V ${middleY} H ${endX} V ${endY}`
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
      labelY: (parent.y + node.y + node.height) / 2,
    })
  }
  const relationEdges: ReviewCanvasRelationEdge[] = []
  for (const relation of relations) {
    const from = placed.get(relation.fromId)
    const to = placed.get(relation.toId)
    if (from === undefined || to === undefined) continue
    relationEdges.push({ ...relation, path: treeEdgePath(from, to) })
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
  const levelBottoms = new Map<number, number>()
  let height = REVIEW_CANVAS_PADDING_PX
  for (let depth = Math.max(...levelHeights.keys()); depth >= 0; depth -= 1) {
    const levelHeight = levelHeights.get(depth)
    if (levelHeight === undefined) throw new RangeError(String(depth))
    height += levelHeight
    levelBottoms.set(depth, height)
    if (depth > 0) height += REVIEW_CANVAS_ROW_GAP_PX
  }
  const spanOf = (id: string): number => {
    const span = spans.get(id)
    if (span === undefined) throw new RangeError(id)
    return span
  }
  const place = (input: ReviewCanvasNodeInput, left: number): void => {
    const node = byId.get(input.id)
    if (node === undefined) throw new RangeError(input.id)
    const bottom = levelBottoms.get(node.depth)
    if (bottom === undefined) throw new RangeError(node.id)
    node.y = bottom - node.height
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

export function computeReviewSourceLayout(inputs: readonly ReviewCanvasNodeInput[]): ReviewCanvasLayout {
  if (inputs.length === 0) return emptyLayout()
  let y = REVIEW_CANVAS_PADDING_PX
  const nodes = [...inputs].sort((left, right) => (left.sourceOrder ?? left.order) - (right.sourceOrder ?? right.order))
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

export function reviewSelectionFallback(
  selectedId: string | null,
  fullNodes: readonly ReviewCanvasNodeInput[],
  visibleIds: ReadonlySet<string>,
): string | null {
  if (selectedId === null) return null
  if (visibleIds.has(selectedId)) return selectedId
  const parents = new Map(fullNodes.flatMap((node) => node.parentId === null ? [] : [[node.id, node.parentId] as const]))
  return nearestVisibleParentId(selectedId, parents, visibleIds) ?? null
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
  const filesById = new Map(analysis.files.map((file) => [file.id, file]))
  const files = analysis.stacks.flatMap((stack) => orderedReviewTree(stack.fileIds.map((id) => {
    const file = filesById.get(id)
    if (file === undefined) throw new RangeError(id)
    return file
  }), fileBranches))
  for (const file of files) {
    orders.set(reviewCanvasFileNodeId(file.id), orders.size)
    const sections = orderedReviewTree(file.sectionTree?.sections ?? [], file.sectionTree?.branches ?? [])
    for (const section of sections) {
      orders.set(reviewCanvasSectionNodeId(file.id, section.id), orders.size)
    }
  }
  return orders
}

function aggregateCanvasFolds(
  nodes: readonly ReviewCanvasNodeInput[],
  cards: Map<string, ReviewCanvasCard>,
): { nodes: ReviewCanvasNodeInput[]; aliases: ReadonlyMap<string, string> } {
  const byId = new Map(nodes.map((node) => [node.id, node]))
  const originalCards = new Map(cards)
  const groups = new Map<string, ReviewCanvasNodeInput>()
  const aliases = new Map<string, string>()
  const result = nodes.filter((node) => node.kind !== 'fold')
  for (const node of nodes) {
    if (node.kind !== 'fold') continue
    let parentId = node.parentId
    const visited = new Set([node.id])
    while (parentId !== null) {
      if (visited.has(parentId)) throw new RangeError(parentId)
      visited.add(parentId)
      const parent = byId.get(parentId)
      if (parent === undefined) throw new RangeError(parentId)
      if (parent.kind !== 'fold') break
      parentId = parent.parentId
    }
    const groupId = parentId ?? `stack:${node.stackId ?? ''}`
    const id = reviewCanvasFoldNodeId(groupId)
    aliases.set(node.id, id)
    const card = originalCards.get(node.id)
    if (card?.kind !== 'fold') throw new RangeError(node.id)
    const previous = groups.get(id)
    if (previous === undefined) {
      groups.set(id, { ...node, id, parentId })
      cards.set(id, { ...card, id, group: { ...card.group, id: groupId } })
    } else {
      const previousCard = cards.get(id)
      if (previousCard?.kind !== 'fold') throw new RangeError(id)
      const nodeIds = new Map([...previousCard.group.nodeIds, ...card.group.nodeIds]
        .map((nodeId) => [relationEndpointNodeId(nodeId), nodeId]))
      cards.set(id, {
        ...previousCard,
        previewTitle: node.order < previous.order ? card.previewTitle : previousCard.previewTitle,
        group: {
          ...previousCard.group,
          nodeIds: [...nodeIds.values()],
          branchCount: previousCard.group.branchCount + card.group.branchCount,
          sectionCount: previousCard.group.sectionCount + card.group.sectionCount,
          changedLineCount: previousCard.group.changedLineCount + card.group.changedLineCount,
        },
      })
      previous.order = Math.min(previous.order, node.order)
      if (previous.sourceOrder !== undefined && node.sourceOrder !== undefined) {
        previous.sourceOrder = Math.min(previous.sourceOrder, node.sourceOrder)
      }
    }
  }
  for (const [oldId, id] of aliases) if (oldId !== id && !groups.has(oldId)) cards.delete(oldId)
  result.push(...groups.values())
  for (const node of result) {
    if (node.parentId !== null) node.parentId = aliases.get(node.parentId) ?? node.parentId
  }
  return { nodes: result, aliases }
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
  const sourceOrders = new Map<string, number>()
  for (const file of analysis.files) {
    sourceOrders.set(reviewCanvasFileNodeId(file.id), sourceOrders.size)
    for (const section of [...(file.sectionTree?.sections ?? [])].sort((left, right) =>
      Math.min(...left.changedLineRanges.map((range) => range.lineStart))
      - Math.min(...right.changedLineRanges.map((range) => range.lineStart)))) {
      sourceOrders.set(reviewCanvasSectionNodeId(file.id, section.id), sourceOrders.size)
    }
  }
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
      sourceOrder: sourceOrders.get(id),
      explanation: analysis.fileTree.flatMap((tree) => tree.tree.branches).find((branch) => branch.childId === file.id)?.explanation,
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
        sourceOrder: sourceOrders.get(sectionNodeId),
        explanation: file.sectionTree?.branches.find((branch) => branch.childId === section.id)?.explanation,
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
    const parentNodeId = group.parentNodeId === undefined || group.parentNodeId === null ? null : relationEndpointNodeId(group.parentNodeId)
    const attachesToFile = fileIds.has(group.parentId) || parentNodeId !== null
    if (!attachesToFile && stackFileIds !== null && group.parentId !== selectedStackId) return
    const groupStack = attachesToFile ? stackOf(group.parentNodeId?.fileId ?? group.parentId) : {
      stackId: group.parentId,
      stackOrder: analysis.stacks.findIndex((stack) => stack.id === group.parentId),
    }
    if (selectedStackId !== null && groupStack.stackId !== selectedStackId) return
    const firstNode = group.nodeIds[0]
    if (firstNode === undefined) throw new RangeError(group.id)
    const previewTitle = firstNode.kind === 'file'
      ? analysis.files.find((file) => file.id === firstNode.fileId)?.path ?? null
      : analysis.files.find((file) => file.id === firstNode.fileId)?.sectionTree?.sections
        .find((section) => section.id === firstNode.sectionId)?.title ?? null
    nodes.push({
      id,
      parentId: parentNodeId ?? (attachesToFile ? reviewCanvasFileNodeId(group.parentId) : null),
      order: Math.min(...group.nodeIds.map((node) => orderOf(relationEndpointNodeId(node)))),
      sourceOrder: Math.min(...group.nodeIds.map((node) => {
        const order = sourceOrders.get(relationEndpointNodeId(node))
        if (order === undefined) throw new RangeError(group.id)
        return order
      })),
      ...groupStack,
      kind: 'fold',
      roleRank: REVIEW_ROLE_RANK.isolated,
      ...sizeOf(id, REVIEW_CANVAS_FOLD_WIDTH_PX, REVIEW_CANVAS_FOLD_HEIGHT_PX),
    })
    cards.set(id, { kind: 'fold', id, group, previewTitle })
  })

  const representativeIds = new Map<string, string>()
  for (const file of files) {
    const fileId = reviewCanvasFileNodeId(file.id)
    const roots = nodes.filter((node) => node.kind === 'section' && node.parentId === fileId)
      .sort((left, right) => left.order - right.order)
    const entry = roots[0] ?? (file.sectionTree !== null && file.sectionTree.sections.length > 0
      ? nodes.find((node) => {
        const card = cards.get(node.id)
        return card?.kind === 'fold' && card.group.nodeIds.some((nodeId) => nodeId.kind === 'section' && nodeId.fileId === file.id)
      }) : undefined)
    representativeIds.set(fileId, entry?.id ?? fileId)
    if (entry === undefined) continue
    const fileNode = nodes.find((node) => node.id === fileId)
    if (fileNode === undefined) throw new RangeError(fileId)
    entry.parentId = fileNode.parentId
    entry.explanation = fileNode.explanation
    for (const root of roots.slice(1)) root.parentId = fileNode.parentId
    cards.delete(fileId)
  }
  const canvasNodes = nodes.filter((node) => representativeIds.get(node.id) === undefined || representativeIds.get(node.id) === node.id)
  for (const node of canvasNodes) {
    if (node.parentId !== null) node.parentId = representativeIds.get(node.parentId) ?? node.parentId
  }
  const aggregated = aggregateCanvasFolds(canvasNodes, cards)
  const representativeOf = (id: string): string => {
    const representative = representativeIds.get(id) ?? id
    return aggregated.aliases.get(representative) ?? representative
  }
  const ordered = treeOrder(aggregated.nodes)
  steps.push(...ordered.filter((node) => node.kind === 'section' || node.kind === 'file').map((node) => node.id))
  fileNodeIds.push(...files.slice().sort((left, right) => orderOf(reviewCanvasFileNodeId(left.id)) - orderOf(reviewCanvasFileNodeId(right.id)))
    .map((file) => {
      const representative = representativeIds.get(reviewCanvasFileNodeId(file.id))
      if (representative === undefined) throw new RangeError(file.id)
      return representativeOf(representative)
    }))
  const { relations: originalRelations, droppedRelationCount, overflowRelationCount } = buildRelations(
    analysis.relations,
    new Set(nodes.map((node) => node.id)),
  )
  const relations = originalRelations.map((relation) => ({
    ...relation,
    fromId: representativeOf(relation.fromId),
    toId: representativeOf(relation.toId),
  })).filter((relation) => relation.fromId !== relation.toId)

  return { nodes: aggregated.nodes, cards, steps, fileNodeIds: [...new Set(fileNodeIds)], relations, droppedRelationCount, overflowRelationCount }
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
  layoutMode: () => 'tree' | 'source' = () => 'tree',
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
    layout: computed(() => layoutMode() === 'source'
      ? computeReviewSourceLayout(constellation.value.nodes)
      : computeReviewCanvasLayout(constellation.value.nodes, constellation.value.relations)),
  }
}
