import { computed } from 'vue'
import type { ComputedRef } from 'vue'

import type {
  ReviewAnalysis,
  ReviewChangeKind,
  ReviewDensity,
  ReviewFile,
  ReviewNodeId,
  ReviewPriority,
  ReviewSection,
} from '@/types/generated/bindings'

export interface ReviewFoldGroup {
  id: string
  parentId: string
  parentNodeId?: ReviewNodeId | null
  reviewPriority: ReviewPriority
  changeKind: ReviewChangeKind
  nodeIds: readonly ReviewNodeId[]
  branchCount: number
  sectionCount: number
  changedLineCount: number
}

export interface ReviewDensityView {
  visibleFileIds: ComputedRef<ReadonlySet<string>>
  visibleFiles: ComputedRef<readonly ReviewFile[]>
  visibleSections: ComputedRef<ReadonlyMap<string, readonly ReviewSection[]>>
  foldGroups: ComputedRef<readonly ReviewFoldGroup[]>
  foldedCount: ComputedRef<number>
  visibleCount: ComputedRef<number>
}

interface DensityState {
  visibleFileIds: ReadonlySet<string>
  visibleFiles: readonly ReviewFile[]
  visibleSections: ReadonlyMap<string, readonly ReviewSection[]>
  foldGroups: readonly ReviewFoldGroup[]
  foldedCount: number
  visibleCount: number
}

function nodeKey(nodeId: ReviewNodeId): string {
  return nodeId.kind === 'file' ? `file:${nodeId.fileId}` : `section:${nodeId.fileId}:${nodeId.sectionId}`
}

export function expansionNodeKey(nodeId: ReviewNodeId): string {
  return JSON.stringify(nodeId.kind === 'file'
    ? [nodeId.kind, nodeId.fileId]
    : [nodeId.kind, nodeId.fileId, nodeId.sectionId])
}

function changedLines(section: ReviewSection): number {
  return section.changedLineRanges.reduce((total, range) => total + Math.max(0, range.lineEnd - range.lineStart) + 1, 0)
}

function fileChangedLines(file: ReviewFile): number {
  return (file.sectionTree?.sections ?? []).reduce((total, section) => total + changedLines(section), 0)
}

function fileSectionCount(file: ReviewFile): number {
  return file.sectionTree?.sections.length ?? 0
}

interface FoldContext {
  primaryNeighborKeys: ReadonlySet<string>
  spineNodeKeys: ReadonlySet<string>
}

function priorityByNodeKey(analysis: ReviewAnalysis): Map<string, ReviewPriority> {
  const priorities = new Map<string, ReviewPriority>()
  for (const file of analysis.files) {
    priorities.set(nodeKey({ kind: 'file', fileId: file.id }), file.reviewPriority)
    for (const section of file.sectionTree?.sections ?? []) {
      priorities.set(nodeKey({ kind: 'section', fileId: file.id, sectionId: section.id }), section.reviewPriority)
    }
  }
  return priorities
}

function fileRootNodes(file: ReviewFile): ReviewNodeId[] {
  const tree = file.sectionTree
  if (tree === null || tree.sections.length === 0) return [{ kind: 'file', fileId: file.id }]
  const children = new Set(tree.branches.map(branch => branch.childId))
  return tree.sections.filter(section => !children.has(section.id))
    .sort((left, right) => left.ranking.orderRank - right.ranking.orderRank || left.id.localeCompare(right.id))
    .map(section => ({ kind: 'section', fileId: file.id, sectionId: section.id }))
}

function computePrimaryNeighborKeys(analysis: ReviewAnalysis, priorities: ReadonlyMap<string, ReviewPriority>): Set<string> {
  const neighbors = new Set<string>()
  const connect = (from: ReviewNodeId, to: ReviewNodeId): void => {
    const fromKey = nodeKey(from)
    const toKey = nodeKey(to)
    if (priorities.get(toKey) === 'primary') neighbors.add(fromKey)
    if (priorities.get(fromKey) === 'primary') neighbors.add(toKey)
  }
  for (const relation of analysis.relations) connect(relation.fromNodeId, relation.toNodeId)
  for (const file of analysis.files) {
    for (const branch of file.sectionTree?.branches ?? []) {
      connect(
        { kind: 'section', fileId: file.id, sectionId: branch.parentId },
        { kind: 'section', fileId: file.id, sectionId: branch.childId },
      )
    }
  }
  const rootsByFileId = new Map(analysis.files.map(file => [file.id, fileRootNodes(file)]))
  for (const { tree } of analysis.fileTree) {
    for (const branch of tree.branches) {
      connect({ kind: 'file', fileId: branch.parentId }, { kind: 'file', fileId: branch.childId })
      const parentRoots = rootsByFileId.get(branch.parentId)
      const childRoots = rootsByFileId.get(branch.childId)
      if (parentRoots === undefined || childRoots === undefined) throw new RangeError(branch.childId)
      const parent = parentRoots[0]
      if (parent === undefined) throw new RangeError(branch.parentId)
      for (const child of childRoots) connect(parent, child)
    }
  }
  return neighbors
}

function computeSpineNodeKeys(analysis: ReviewAnalysis): Set<string> {
  const filesById = new Map(analysis.files.map((file) => [file.id, file]))
  const spine = new Set<string>()
  for (const stack of analysis.stacks) {
    for (const fileId of stack.fileIds) {
      const file = filesById.get(fileId)
      if (file === undefined) continue
      if (file.ranking.role === 'contract') {
        spine.add(nodeKey({ kind: 'file', fileId: file.id }))
      }
      for (const section of file.sectionTree?.sections ?? []) {
        if (section.ranking.role === 'contract') {
          spine.add(nodeKey({ kind: 'section', fileId: file.id, sectionId: section.id }))
        }
      }
    }
  }
  return spine
}

function folds(nodeId: ReviewNodeId, priority: ReviewPriority, density: ReviewDensity, context: FoldContext): boolean {
  if (density === '10x') return false
  if (density === '0.1x') {
    if (priority === 'primary') return false
    return !context.spineNodeKeys.has(nodeKey(nodeId))
  }
  if (priority !== 'skim') return false
  return !context.primaryNeighborKeys.has(nodeKey(nodeId))
}

function visibleParent(
  id: string,
  parents: ReadonlyMap<string, string>,
  visible: ReadonlySet<string>,
): string | null {
  const visited = new Set([id])
  let parent = parents.get(id)
  while (parent !== undefined) {
    if (visited.has(parent)) throw new RangeError(id)
    if (visible.has(parent)) return parent
    visited.add(parent)
    parent = parents.get(parent)
  }
  return null
}

function emptyState(): DensityState {
  return {
    visibleFileIds: new Set<string>(),
    visibleFiles: [],
    visibleSections: new Map<string, readonly ReviewSection[]>(),
    foldGroups: [],
    foldedCount: 0,
    visibleCount: 0,
  }
}

function sectionFolds(
  file: ReviewFile,
  density: ReviewDensity,
  unfolded: ReadonlySet<string>,
  context: FoldContext,
): { visible: readonly ReviewSection[]; groups: readonly ReviewFoldGroup[]; folded: number } {
  const tree = file.sectionTree
  if (tree === null) return { visible: [], groups: [], folded: 0 }
  const branchChildren = new Set(tree.branches.map((branch) => branch.childId))
  const visible: ReviewSection[] = []
  const hiddenSections: ReviewSection[] = []
  const parents = new Map(tree.branches.map((branch) => [branch.childId, branch.parentId]))
  for (const section of tree.sections) {
    const sectionNodeId: ReviewNodeId = { kind: 'section', fileId: file.id, sectionId: section.id }
    const hides = folds(sectionNodeId, section.reviewPriority, density, context)
      && !unfolded.has(expansionNodeKey(sectionNodeId))
    if (!hides) {
      visible.push(section)
      continue
    }
    hiddenSections.push(section)
  }
  const hidden = new Map<string, ReviewSection[]>()
  const visibleIds = new Set(visible.map((section) => section.id))
  for (const section of hiddenSections) {
    const parent = visibleParent(section.id, parents, visibleIds)
    const key = parent === null ? nodeKey({ kind: 'file', fileId: file.id })
      : nodeKey({ kind: 'section', fileId: file.id, sectionId: parent })
    const bucket = hidden.get(key)
    if (bucket === undefined) hidden.set(key, [section])
    else bucket.push(section)
  }
  const groups: ReviewFoldGroup[] = []
  let folded = 0
  for (const [key, sections] of hidden) {
    const first = sections[0]
    if (first === undefined) continue
    folded += sections.length
    groups.push({
      id: key,
      parentId: file.id,
      parentNodeId: (() => {
        const parent = visibleParent(first.id, parents, visibleIds)
        return parent === null ? { kind: 'file' as const, fileId: file.id }
          : { kind: 'section' as const, fileId: file.id, sectionId: parent }
      })(),
      reviewPriority: first.reviewPriority,
      changeKind: first.changeKind,
      nodeIds: sections.map((section) => ({ kind: 'section', fileId: file.id, sectionId: section.id })),
      branchCount: sections.filter((section) => branchChildren.has(section.id)).length,
      sectionCount: sections.length,
      changedLineCount: sections.reduce((total, section) => total + changedLines(section), 0),
    })
  }
  return { visible, groups, folded }
}

function fileFolds(
  analysis: ReviewAnalysis,
  hiddenFileIds: ReadonlySet<string>,
): readonly ReviewFoldGroup[] {
  const filesById = new Map(analysis.files.map((file) => [file.id, file]))
  const treesByStackId = new Map(analysis.fileTree.map((tree) => [tree.stackId, tree]))
  const groups: ReviewFoldGroup[] = []
  for (const stack of analysis.stacks) {
    const branchChildren = new Set((treesByStackId.get(stack.id)?.tree.branches ?? []).map((branch) => branch.childId))
    const parents = new Map((treesByStackId.get(stack.id)?.tree.branches ?? []).map((branch) => [branch.childId, branch.parentId]))
    const visibleIds = new Set(stack.fileIds.filter((id) => !hiddenFileIds.has(id)))
    const hidden = new Map<string, ReviewFile[]>()
    for (const fileId of stack.fileIds) {
      if (!hiddenFileIds.has(fileId)) continue
      const file = filesById.get(fileId)
      if (file === undefined) continue
      const key = visibleParent(file.id, parents, visibleIds) ?? stack.id
      const bucket = hidden.get(key) ?? []
      bucket.push(file)
      hidden.set(key, bucket)
    }
    for (const [key, files] of hidden) {
      const first = files[0]
      if (first === undefined) continue
      groups.push({
        id: `${stack.id}:${key}`,
        parentId: key,
        parentNodeId: visibleIds.has(key) ? { kind: 'file', fileId: key } : null,
        reviewPriority: first.reviewPriority,
        changeKind: first.changeKind,
        nodeIds: files.flatMap((file): ReviewNodeId[] => {
          const sections = file.sectionTree?.sections ?? []
          return sections.length === 0 ? [{ kind: 'file', fileId: file.id }]
            : sections.map((section) => ({ kind: 'section', fileId: file.id, sectionId: section.id }))
        }),
        branchCount: files.filter((file) => branchChildren.has(file.id)).length,
        sectionCount: files.reduce((total, file) => total + fileSectionCount(file), 0),
        changedLineCount: files.reduce((total, file) => total + fileChangedLines(file), 0),
      })
    }
  }
  return groups
}

export function computeReviewDensity(
  analysis: ReviewAnalysis | null,
  density: ReviewDensity,
  expandedNodeKeysByStackId: ReadonlyMap<string, ReadonlySet<string>> = new Map(),
): DensityState {
  const current = analysis
  if (current === null) return emptyState()
  const chosen = density
  const stackIdByFileId = new Map<string, string>()
  for (const stack of current.stacks) {
    for (const fileId of stack.fileIds) stackIdByFileId.set(fileId, stack.id)
  }
  const isExpanded = (nodeId: ReviewNodeId): boolean => {
    const stackId = stackIdByFileId.get(nodeId.fileId)
    return stackId !== undefined
      && (expandedNodeKeysByStackId.get(stackId)?.has(expansionNodeKey(nodeId)) ?? false)
  }
  const priorities = priorityByNodeKey(current)
  const context: FoldContext = {
    primaryNeighborKeys: computePrimaryNeighborKeys(current, priorities),
    spineNodeKeys: computeSpineNodeKeys(current),
  }
  const visibleFiles: ReviewFile[] = []
  const hiddenFileIds = new Set<string>()
  for (const file of current.files) {
    const fileNodeId: ReviewNodeId = { kind: 'file', fileId: file.id }
    const hasVisibleSection = (file.sectionTree?.sections ?? []).some((section) => {
      const sectionNodeId: ReviewNodeId = { kind: 'section', fileId: file.id, sectionId: section.id }
      return !folds(sectionNodeId, section.reviewPriority, chosen, context) || isExpanded(sectionNodeId)
    })
    const hides = folds(fileNodeId, file.reviewPriority, chosen, context)
      && !isExpanded(fileNodeId) && !hasVisibleSection
    if (hides) hiddenFileIds.add(file.id)
    else visibleFiles.push(file)
  }
  const visibleSections = new Map<string, readonly ReviewSection[]>()
  const foldGroups: ReviewFoldGroup[] = [...fileFolds(current, hiddenFileIds)]
  let foldedCount = current.files.filter((file) => hiddenFileIds.has(file.id))
    .reduce((total, file) => total + Math.max(1, fileSectionCount(file)), 0)
  let visibleCount = 0
  for (const file of visibleFiles) {
    const stackId = stackIdByFileId.get(file.id)
    const unfolded = stackId === undefined ? new Set<string>() : expandedNodeKeysByStackId.get(stackId) ?? new Set<string>()
    const outcome = sectionFolds(file, chosen, unfolded, context)
    visibleSections.set(file.id, outcome.visible)
    foldGroups.push(...outcome.groups)
    foldedCount += outcome.folded
    visibleCount += fileSectionCount(file) === 0 ? 1 : outcome.visible.length
  }
  return {
    visibleFileIds: new Set(visibleFiles.map((file) => file.id)),
    visibleFiles,
    visibleSections,
    foldGroups,
    foldedCount,
    visibleCount,
  }
}

export function useReviewDensity(
  analysis: () => ReviewAnalysis | null,
  density: () => ReviewDensity,
  expandedNodeKeysByStackId: () => ReadonlyMap<string, ReadonlySet<string>>,
): ReviewDensityView {
  const state = computed(() => computeReviewDensity(analysis(), density(), expandedNodeKeysByStackId()))

  return {
    visibleFileIds: computed(() => state.value.visibleFileIds),
    visibleFiles: computed(() => state.value.visibleFiles),
    visibleSections: computed(() => state.value.visibleSections),
    foldGroups: computed(() => state.value.foldGroups),
    foldedCount: computed(() => state.value.foldedCount),
    visibleCount: computed(() => state.value.visibleCount),
  }
}
