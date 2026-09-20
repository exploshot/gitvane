import { computed } from 'vue'
import type { ComputedRef } from 'vue'

import { REVIEW_FOLDED_CHANGE_KINDS } from '@/constants/reviewAnalysis'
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

function changedLines(section: ReviewSection): number {
  return section.changedLineRanges.reduce((total, range) => total + Math.max(0, range.lineEnd - range.lineStart) + 1, 0)
}

function fileChangedLines(file: ReviewFile): number {
  return (file.sectionTree?.sections ?? []).reduce((total, section) => total + changedLines(section), 0)
}

function fileSectionCount(file: ReviewFile): number {
  return file.sectionTree?.sections.length ?? 0
}

function folds(priority: ReviewPriority, kind: ReviewChangeKind, density: ReviewDensity): boolean {
  if (density === '10x') return false
  if (density === '0.1x') return priority !== 'primary'
  return REVIEW_FOLDED_CHANGE_KINDS.includes(kind)
}

function groupKey(priority: ReviewPriority, kind: ReviewChangeKind): string {
  return `${priority}:${kind}`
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
): { visible: readonly ReviewSection[]; groups: readonly ReviewFoldGroup[]; folded: number } {
  const tree = file.sectionTree
  if (tree === null) return { visible: [], groups: [], folded: 0 }
  const branchChildren = new Set(tree.branches.map((branch) => branch.childId))
  const visible: ReviewSection[] = []
  const hidden = new Map<string, ReviewSection[]>()
  for (const section of tree.sections) {
    const hides = folds(section.reviewPriority, section.changeKind, density)
      && !unfolded.has(nodeKey({ kind: 'section', fileId: file.id, sectionId: section.id }))
    if (!hides) {
      visible.push(section)
      continue
    }
    const key = groupKey(section.reviewPriority, section.changeKind)
    const bucket = hidden.get(key) ?? []
    bucket.push(section)
    hidden.set(key, bucket)
  }
  const groups: ReviewFoldGroup[] = []
  let folded = 0
  for (const [key, sections] of hidden) {
    const first = sections[0]
    if (first === undefined) continue
    folded += sections.length
    groups.push({
      id: `${file.id}:${key}`,
      parentId: file.id,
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
    const hidden = new Map<string, ReviewFile[]>()
    for (const fileId of stack.fileIds) {
      if (!hiddenFileIds.has(fileId)) continue
      const file = filesById.get(fileId)
      if (file === undefined) continue
      const key = groupKey(file.reviewPriority, file.changeKind)
      const bucket = hidden.get(key) ?? []
      bucket.push(file)
      hidden.set(key, bucket)
    }
    for (const [key, files] of hidden) {
      const first = files[0]
      if (first === undefined) continue
      groups.push({
        id: `${stack.id}:${key}`,
        parentId: stack.id,
        reviewPriority: first.reviewPriority,
        changeKind: first.changeKind,
        nodeIds: files.map((file) => ({ kind: 'file', fileId: file.id })),
        branchCount: files.filter((file) => branchChildren.has(file.id)).length,
        sectionCount: files.reduce((total, file) => total + fileSectionCount(file), 0),
        changedLineCount: files.reduce((total, file) => total + fileChangedLines(file), 0),
      })
    }
  }
  return groups
}

export function useReviewDensity(
  analysis: () => ReviewAnalysis | null,
  density: () => ReviewDensity,
  expandedNodes: () => readonly ReviewNodeId[],
): ReviewDensityView {
  const state = computed<DensityState>(() => {
    const current = analysis()
    if (current === null) return emptyState()
    const chosen = density()
    const unfolded = new Set(expandedNodes().map(nodeKey))
    const visibleFiles: ReviewFile[] = []
    const hiddenFileIds = new Set<string>()
    for (const file of current.files) {
      const hides = folds(file.reviewPriority, file.changeKind, chosen)
        && !unfolded.has(nodeKey({ kind: 'file', fileId: file.id }))
      if (hides) hiddenFileIds.add(file.id)
      else visibleFiles.push(file)
    }
    const visibleSections = new Map<string, readonly ReviewSection[]>()
    const foldGroups: ReviewFoldGroup[] = [...fileFolds(current, hiddenFileIds)]
    let foldedCount = hiddenFileIds.size
    let visibleCount = visibleFiles.length
    for (const file of visibleFiles) {
      const outcome = sectionFolds(file, chosen, unfolded)
      visibleSections.set(file.id, outcome.visible)
      foldGroups.push(...outcome.groups)
      foldedCount += outcome.folded
      visibleCount += outcome.visible.length
    }
    return {
      visibleFileIds: new Set(visibleFiles.map((file) => file.id)),
      visibleFiles,
      visibleSections,
      foldGroups,
      foldedCount,
      visibleCount,
    }
  })

  return {
    visibleFileIds: computed(() => state.value.visibleFileIds),
    visibleFiles: computed(() => state.value.visibleFiles),
    visibleSections: computed(() => state.value.visibleSections),
    foldGroups: computed(() => state.value.foldGroups),
    foldedCount: computed(() => state.value.foldedCount),
    visibleCount: computed(() => state.value.visibleCount),
  }
}
