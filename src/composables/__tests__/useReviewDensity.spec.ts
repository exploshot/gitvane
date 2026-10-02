import { describe, expect, it } from 'vitest'
import { ref } from 'vue'

import { expansionNodeKey, useReviewDensity } from '@/composables/useReviewDensity'
import {
  REVIEW_CHANGE_KIND_GROUPS,
  REVIEW_FOLDED_CHANGE_KINDS,
  REVIEW_PRIORITY_LABELS,
  REVIEW_PRIORITY_ORDER,
} from '@/constants/reviewAnalysis'
import { REVIEW_RELATION_KIND_WEIGHTS } from '@/constants/reviewOrder'
import { reviewAnalysis, reviewNodeRanking } from '@/tests/support/reviewAnalysisFixtures'
import type {
  ReviewAnalysis,
  ReviewChangeKind,
  ReviewDensity,
  ReviewNodeId,
  ReviewPriority,
} from '@/types/generated/bindings'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)

function range(lineStart: number, lineEnd: number) {
  return { filePath: 'src/request.ts', side: 'new' as const, lineStart, lineEnd, baseOid, headOid, contextHash: digest, targetHash: digest }
}

function file(id: string, reviewPriority: ReviewPriority, changeKind: ReviewChangeKind, sectionKinds: readonly (readonly [string, ReviewPriority, ReviewChangeKind])[]) {
  return {
    id,
    path: `src/${id}.ts`,
    previousPath: null,
    reviewPriority,
    changeKind,
    explanation: `The ${id} change.`,
    lineCoverage: { kind: 'complete' as const },
    sectionTree: sectionKinds.length === 0 ? null : {
      sections: sectionKinds.map(([sectionId, priority, kind]) => ({
        id: sectionId,
        title: sectionId,
        reviewPriority: priority,
        changeKind: kind,
        explanation: `Inspect ${sectionId}.`,
        changedLineRanges: [range(1, 3)],
      })),
      branches: [],
    },
  }
}

function analysis(): ReviewAnalysis {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pull-request-1', baseOid, headOid },
    intent: 'Confirm the request path.',
    summary: 'Inspect the runtime change, then its generated output.',
    confidence: null,
    stacks: [{ id: 'request-path', title: 'Request path', explanation: 'Runtime first.', fileIds: ['runtime', 'generated', 'docs'] }],
    files: [
      file('runtime', 'primary', 'runtime', [['handler', 'primary', 'runtime'], ['imports', 'skim', 'imports']]),
      file('generated', 'skim', 'generated', [['bundle', 'skim', 'generated']]),
      file('docs', 'secondary', 'docs', [['readme', 'secondary', 'docs']]),
    ],
    fileTree: [{ stackId: 'request-path', tree: { branches: [] } }],
  })
}

function view(density: ReviewDensity, expandedNodes: readonly ReviewNodeId[] = []) {
  const plan = ref<ReviewAnalysis | null>(analysis())
  const expandedNodeKeysByStackId = new Map<string, Set<string>>()
  for (const node of expandedNodes) {
    const stackId = plan.value?.stacks.find(stack => stack.fileIds.includes(node.fileId))?.id
    if (stackId === undefined) throw new Error(`no stack for ${node.fileId}`)
    const keys = expandedNodeKeysByStackId.get(stackId) ?? new Set<string>()
    keys.add(expansionNodeKey(node))
    expandedNodeKeysByStackId.set(stackId, keys)
  }
  return useReviewDensity(() => plan.value, () => density, () => expandedNodeKeysByStackId)
}

describe('useReviewDensity', () => {
  it('declares one fold rule per change kind and a folded subset that is not empty', () => {
    const kinds = Object.keys(REVIEW_CHANGE_KIND_GROUPS) as ReviewChangeKind[]
    expect(kinds.length).toBeGreaterThanOrEqual(3)
    expect(REVIEW_FOLDED_CHANGE_KINDS.length).toBeGreaterThanOrEqual(1)
    expect(REVIEW_FOLDED_CHANGE_KINDS.length).toBeLessThan(kinds.length)
    expect(REVIEW_PRIORITY_ORDER).toHaveLength(Object.keys(REVIEW_PRIORITY_LABELS).length)
  })

  it('folds nothing at the detailed density', () => {
    const plan = analysis()
    const sections = plan.files.reduce((total, current) => total + (current.sectionTree?.sections.length ?? 0), 0)
    expect(plan.files.length).toBeGreaterThanOrEqual(3)
    const detailed = view('10x')
    expect(detailed.foldedCount.value).toBe(0)
    expect(detailed.foldGroups.value).toHaveLength(0)
    expect(detailed.visibleCount.value).toBe(sections)
  })

  it('folds every noise node at the balanced density', () => {
    const plan = analysis()
    const noiseFiles = plan.files.filter((current) => REVIEW_FOLDED_CHANGE_KINDS.includes(current.changeKind))
    expect(noiseFiles.length).toBeGreaterThanOrEqual(1)
    const balanced = view('1x')
    expect([...balanced.visibleFileIds.value]).toEqual(plan.files
      .filter((current) => !REVIEW_FOLDED_CHANGE_KINDS.includes(current.changeKind))
      .map((current) => current.id))
    expect(balanced.visibleSections.value.get('runtime')?.map((section) => section.id)).toEqual(['handler'])
    expect(balanced.foldGroups.value.map((group) => group.id)).toEqual([
      'request-path:request-path',
      'file:runtime',
    ])
    expect(balanced.foldedCount.value).toBe(noiseFiles.length + 1)
  })

  it('folds everything below primary at the essentials density', () => {
    const plan = analysis()
    const primary = plan.files.filter((current) => current.reviewPriority === 'primary')
    expect(primary.length).toBeGreaterThanOrEqual(1)
    expect(primary.length).toBeLessThan(plan.files.length)
    const essentials = view('0.1x')
    expect([...essentials.visibleFileIds.value]).toEqual(primary.map((current) => current.id))
    expect(essentials.visibleSections.value.get('runtime')?.map((section) => section.id)).toEqual(['handler'])
  })

  it('keeps a per-node unfold visible above its density rule', () => {
    const unfolded = view('1x', [
      { kind: 'file', fileId: 'generated' },
      { kind: 'section', fileId: 'runtime', sectionId: 'imports' },
    ])
    expect([...unfolded.visibleFileIds.value]).toContain('generated')
    expect(unfolded.visibleSections.value.get('runtime')?.map((section) => section.id)).toEqual(['handler', 'imports'])
    expect(unfolded.foldGroups.value.filter((group) => group.parentId === 'runtime')).toHaveLength(0)
  })

  it('counts the changed lines and sections a fold hides', () => {
    const plan = analysis()
    const generated = plan.files.find((current) => current.id === 'generated')
    expect(generated).toBeDefined()
    const group = view('1x').foldGroups.value.find((candidate) => candidate.id === 'request-path:request-path')
    expect(group?.nodeIds).toEqual([{ kind: 'section', fileId: 'generated', sectionId: 'bundle' }])
    expect(group?.sectionCount).toBe(generated?.sectionTree?.sections.length)
    expect(group?.changedLineCount).toBe(3)
  })

  it('yields an empty plan when there is no analysis', () => {
    const empty = useReviewDensity(() => null, () => '1x', () => new Map())
    expect(empty.visibleFiles.value).toHaveLength(0)
    expect(empty.foldGroups.value).toHaveLength(0)
    expect(empty.foldedCount.value).toBe(0)
    expect(empty.visibleCount.value).toBe(0)
  })

  it('keeps only the skim node with a primary-relation neighbor visible at 1x, folding the unrelated skim node', () => {
    const plan = reviewAnalysis({
      scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pull-request-1', baseOid, headOid },
      intent: 'Confirm the relation-based fold exception.',
      summary: 'A primary file with two skim neighbors, one related.',
      confidence: null,
      stacks: [{ id: 'stack', title: 'Stack', explanation: 'One stack.', fileIds: ['runtime', 'linked-skim', 'isolated-skim'] }],
      files: [
        file('runtime', 'primary', 'runtime', []),
        file('linked-skim', 'skim', 'generated', []),
        file('isolated-skim', 'skim', 'generated', []),
      ],
      fileTree: [{ stackId: 'stack', tree: { branches: [] } }],
      relations: [{
        fromNodeId: { kind: 'file', fileId: 'linked-skim' },
        toNodeId: { kind: 'file', fileId: 'runtime' },
        kind: 'moduleImport',
        weight: REVIEW_RELATION_KIND_WEIGHTS.moduleImport,
        evidence: { kind: 'importSpecifier', specifier: './runtime' },
      }],
    })
    const balanced = useReviewDensity(() => plan, () => '1x', () => new Map())
    expect([...balanced.visibleFileIds.value]).toEqual(['runtime', 'linked-skim'])
    expect(balanced.foldGroups.value.flatMap((group) => group.nodeIds)).toEqual([{ kind: 'file', fileId: 'isolated-skim' }])
  })

  it('keeps the stack spine, the earliest contract-role node, visible at 0.1x despite non-primary priority', () => {
    const plan = reviewAnalysis({
      scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pull-request-1', baseOid, headOid },
      intent: 'Confirm the spine fold exception.',
      summary: 'A stack whose earliest contract-role node must remain visible.',
      confidence: null,
      stacks: [{ id: 'stack', title: 'Stack', explanation: 'One stack.', fileIds: ['contract-file', 'other-file'] }],
      files: [
        { ...file('contract-file', 'secondary', 'runtime', []), ranking: reviewNodeRanking({ role: 'contract', orderRank: 0 }) },
        { ...file('other-file', 'secondary', 'runtime', []), ranking: reviewNodeRanking({ role: 'isolated', orderRank: 1 }) },
      ],
      fileTree: [{ stackId: 'stack', tree: { branches: [] } }],
    })
    const essentials = useReviewDensity(() => plan, () => '0.1x', () => new Map())
    expect([...essentials.visibleFileIds.value]).toEqual(['contract-file'])
  })
})
