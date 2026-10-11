import { REVIEW_CANVAS_CARD_HEIGHT_PX, REVIEW_CANVAS_CARD_WIDTH_PX, REVIEW_CANVAS_FILE_HEIGHT_PX, REVIEW_CANVAS_FILE_WIDTH_PX, REVIEW_CANVAS_FOLD_HEIGHT_PX, REVIEW_CANVAS_FOLD_WIDTH_PX } from '@/constants/reviewCanvas';
import { REVIEW_ROLE_RANK } from '@/constants/reviewOrder';
import type { ReviewFoldGroup } from '@/composables/useReviewDensity';
import type { ReviewAnalysis, ReviewBranch, ReviewFile, ReviewSection, ReviewStackTree } from '@/types/generated/bindings';
import { NO_NODE_SIZE_OVERRIDES, reviewCanvasFileNodeId, reviewCanvasSectionNodeId, reviewCanvasFoldNodeId, relationEndpointNodeId, earliestChangedLine, buildRelations, treeOrder } from '@/composables/reviewCanvasGeometry';
import type { ReviewCanvasNodeInput, ReviewCanvasCard, ReviewConstellation, ReviewCanvasNodeSizes, ReviewCanvasNodeSize } from '@/composables/reviewCanvasGeometry';

export * from '@/composables/reviewCanvasGeometry'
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
  const fileBranchByChild = new Map(analysis.fileTree.flatMap(tree => tree.tree.branches).map(branch => [branch.childId, branch]))
  const sourceOrders = new Map<string, number>()
  for (const file of analysis.files) {
    sourceOrders.set(reviewCanvasFileNodeId(file.id), sourceOrders.size)
    for (const section of [...(file.sectionTree?.sections ?? [])].sort((left, right) =>
      earliestChangedLine(left) - earliestChangedLine(right))) {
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
      explanation: fileBranchByChild.get(file.id)?.explanation,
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
  const rootSectionsByFile = new Map<string, ReviewCanvasNodeInput[]>()
  const nodeById = new Map(nodes.map(node => [node.id, node]))
  for (const node of nodes) {
    if (node.kind !== 'section' || node.parentId === null || !node.parentId.startsWith('file:')) continue
    const roots = rootSectionsByFile.get(node.parentId) ?? []
    roots.push(node)
    rootSectionsByFile.set(node.parentId, roots)
  }
  for (const file of files) {
    const fileId = reviewCanvasFileNodeId(file.id)
    const roots = (rootSectionsByFile.get(fileId) ?? []).sort((left, right) => left.order - right.order)
    const entry = roots[0] ?? (file.sectionTree !== null && file.sectionTree.sections.length > 0
      ? nodes.find((node) => {
        const card = cards.get(node.id)
        return card?.kind === 'fold' && card.group.nodeIds.some((nodeId) => nodeId.kind === 'section' && nodeId.fileId === file.id)
      }) : undefined)
    representativeIds.set(fileId, entry?.id ?? fileId)
    if (entry === undefined) continue
    const fileNode = nodeById.get(fileId)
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
