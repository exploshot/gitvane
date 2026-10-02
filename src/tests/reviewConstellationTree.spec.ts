import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewSectionContext from '@/components/molecules/GcReviewSectionContext.vue'

import {
  buildReviewConstellation,
  computeReviewCanvasLayout,
  computeReviewSourceLayout,
  reviewCanvasFileNodeId,
  reviewCanvasSectionNodeId,
  reviewSelectionFallback,
} from '@/composables/useReviewConstellationLayout'
import type { ReviewCanvasNodeInput } from '@/composables/useReviewConstellationLayout'
import { computeReviewDensity, expansionNodeKey } from '@/composables/useReviewDensity'
import { REVIEW_CANVAS_ARROW_GAP_PX } from '@/constants/reviewCanvas'
import { reviewAnalysis, reviewNodeRanking, reviewStack } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnalysis, ReviewDensity, ReviewNodeId } from '@/types/generated/bindings'

function node(id: string, parentId: string | null, order: number, stackOrder = 0): ReviewCanvasNodeInput {
  return { id, parentId, order, stackOrder, kind: 'section', width: 288, height: 168, roleRank: 0 }
}

function plan(): ReviewAnalysis {
  const section = (id: string, priority: 'primary' | 'secondary' | 'skim', kind: 'runtime' | 'imports' = 'runtime') => ({
    id, title: id, reviewPriority: priority, changeKind: kind, explanation: id,
    changedLineRanges: [{ filePath: 'a.ts', side: 'new' as const, lineStart: 1, lineEnd: 2,
      baseOid: '1'.repeat(40), headOid: '2'.repeat(40), contextHash: 'a'.repeat(64), targetHash: 'b'.repeat(64) }],
  })
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'a', providerRepositoryId: 'r', pullRequestId: 'p',
      baseOid: '1'.repeat(40), headOid: '2'.repeat(40) },
    intent: 'Review', summary: 'Review', confidence: null,
    stacks: [
      { id: 'first', title: 'First', explanation: 'First', fileIds: ['a'] },
      { id: 'second', title: 'Second', explanation: 'Second', fileIds: ['b'] },
    ],
    files: [
      { id: 'b', path: 'b.ts', previousPath: null, reviewPriority: 'primary', changeKind: 'runtime', explanation: 'B',
        lineCoverage: { kind: 'complete' }, sectionTree: { sections: [section('b-root', 'primary')], branches: [] } },
      { id: 'a', path: 'a.ts', previousPath: null, reviewPriority: 'primary', changeKind: 'runtime', explanation: 'A',
        lineCoverage: { kind: 'complete' }, sectionTree: {
          sections: [section('root', 'primary'), section('later', 'primary'), section('earlier', 'primary'),
            section('noise', 'skim'), section('imports', 'skim', 'imports'), section('nested-noise', 'skim'),
            { ...section('contract', 'secondary'), ranking: reviewNodeRanking({ role: 'contract' }) }],
          branches: [
            { parentId: 'root', childId: 'earlier', order: 0, explanation: 'Read earlier first' },
            { parentId: 'root', childId: 'later', order: 1, explanation: 'Read later second' },
            { parentId: 'root', childId: 'noise', order: 2, explanation: 'Noise' },
            { parentId: 'root', childId: 'imports', order: 3, explanation: 'Imports' },
            { parentId: 'earlier', childId: 'nested-noise', order: 0, explanation: 'Nested noise' },
            { parentId: 'root', childId: 'contract', order: 4, explanation: 'Contract' },
          ],
        } },
    ],
    fileTree: [{ stackId: 'first', tree: { branches: [] } }, { stackId: 'second', tree: { branches: [] } }],
  })
}

function constellation(analysis: ReviewAnalysis, density: ReviewDensity) {
  const state = computeReviewDensity(analysis, density)
  return buildReviewConstellation(analysis, state.visibleFiles, state.visibleSections, state.foldGroups, null)
}

function expansionKeysByStackId(analysis: ReviewAnalysis, nodes: readonly ReviewNodeId[]): Map<string, Set<string>> {
  const keysByStackId = new Map<string, Set<string>>()
  for (const node of nodes) {
    const stackId = analysis.stacks.find(stack => stack.fileIds.includes(node.fileId))?.id
    if (stackId === undefined) throw new Error(`no stack for ${node.fileId}`)
    const keys = keysByStackId.get(stackId) ?? new Set<string>()
    keys.add(expansionNodeKey(node))
    keysByStackId.set(stackId, keys)
  }
  return keysByStackId
}

describe('bottom-root review trees', () => {
  it('puts every root on the bottom row and all children above their parent', () => {
    const inputs = [node('root', null, 0), node('left', 'root', 1), node('right', 'root', 2),
      node('leaf', 'left', 3), node('other-root', null, 4, 1)]
    const layout = computeReviewCanvasLayout(inputs)
    expect(layout.nodes).toHaveLength(5)
    const roots = layout.nodes.filter((entry) => entry.parentId === null)
    expect(roots).toHaveLength(2)
    const bottom = Math.max(...layout.nodes.map((entry) => entry.y + entry.height))
    for (const root of roots) expect(root.y + root.height).toBe(bottom)
    const children = layout.nodes.filter((entry) => entry.parentId !== null)
    expect(children).toHaveLength(3)
    for (const child of children) {
      const parent = layout.nodes.find((entry) => entry.id === child.parentId)!
      expect(child.y + child.height).toBeLessThan(parent.y)
    }
    const root = layout.nodes.find((entry) => entry.id === 'root')!
    const childrenCenters = children.filter((entry) => entry.parentId === root.id).map((entry) => entry.x + entry.width / 2)
    expect(childrenCenters).toHaveLength(2)
    expect(root.x + root.width / 2).toBe((Math.min(...childrenCenters) + Math.max(...childrenCenters)) / 2)
    for (const edge of layout.edges) {
      const parent = layout.nodes.find((entry) => entry.id === edge.parentId)!
      const child = layout.nodes.find((entry) => entry.id === edge.childId)!
      expect(edge.path.startsWith(`M ${parent.x + parent.width / 2} ${parent.y} `)).toBe(true)
      expect(edge.path.endsWith(`V ${child.y + child.height + REVIEW_CANVAS_ARROW_GAP_PX}`)).toBe(true)
    }
  })

  it('keeps skim parents and children of primary sections unfolded at 1x', () => {
    const analysis = plan()
    const file = analysis.files.find(file => file.id === 'a')!
    const tree = file.sectionTree!
    tree.sections.find(section => section.id === 'root')!.reviewPriority = 'secondary'
    tree.sections.find(section => section.id === 'earlier')!.reviewPriority = 'skim'
    tree.sections.find(section => section.id === 'nested-noise')!.reviewPriority = 'primary'
    tree.branches.find(branch => branch.childId === 'noise')!.parentId = 'later'
    const state = computeReviewDensity(analysis, '1x')
    expect(state.visibleSections.get('a')!.map(section => section.id)).toEqual([
      'root', 'later', 'earlier', 'noise', 'nested-noise', 'contract',
    ])
    expect(state.visibleCount).toBe(7)
    expect(state.foldGroups.flatMap(group => group.nodeIds)).toEqual([
      { kind: 'section', fileId: 'a', sectionId: 'imports' },
    ])
  })

  it('keeps skim file parents and children beside primary files at 1x', () => {
    const analysis = plan()
    analysis.stacks = [{ ...analysis.stacks[0]!, fileIds: ['a', 'b'] }]
    analysis.files = analysis.files.map(file => ({ ...file, sectionTree: null,
      reviewPriority: file.id === 'a' ? 'primary' : 'skim' }))
    analysis.fileTree = [{ stackId: 'first', tree: { branches: [
      { parentId: 'a', childId: 'b', order: 0, explanation: 'Child' },
    ] } }]
    expect(computeReviewDensity(analysis, '1x').visibleFiles.map(file => file.id)).toEqual(['b', 'a'])
    analysis.fileTree[0]!.tree.branches[0] = { parentId: 'b', childId: 'a', order: 0, explanation: 'Parent' }
    expect(computeReviewDensity(analysis, '1x').visibleFiles.map(file => file.id)).toEqual(['b', 'a'])
  })

  it('keeps entry sections beside a primary section across a file-tree branch', () => {
    const analysis = plan()
    analysis.stacks = [{ ...analysis.stacks[0]!, fileIds: ['a', 'b'] }]
    analysis.fileTree = [{ stackId: 'first', tree: { branches: [
      { parentId: 'a', childId: 'b', order: 0, explanation: 'Supporting section' },
    ] } }]
    const child = analysis.files.find(file => file.id === 'b')!
    child.reviewPriority = 'skim'
    child.sectionTree!.sections[0]!.reviewPriority = 'skim'
    expect(computeReviewDensity(analysis, '1x').visibleSections.get('b')!.map(section => section.id))
      .toEqual(['b-root'])
  })

  it('keeps every contract section across stacks and file ranks at 0.1x', () => {
    const analysis = plan()
    for (const file of analysis.files) {
      file.ranking = reviewNodeRanking({ role: 'contract', orderRank: 0 })
      for (const section of file.sectionTree!.sections) {
        section.reviewPriority = 'secondary'
        section.ranking = reviewNodeRanking({ role: 'contract', orderRank: 10 })
      }
    }
    const state = computeReviewDensity(analysis, '0.1x')
    expect(state.visibleFiles).toHaveLength(2)
    expect(state.visibleSections.get('a')).toHaveLength(7)
    expect(state.visibleSections.get('b')).toHaveLength(1)
    expect(state.visibleCount).toBe(8)
    expect(state.foldedCount).toBe(0)
  })

  it('uses section entries instead of synthetic file roots and walks branch order globally across stacks', () => {
    const result = constellation(plan(), '10x')
    expect(result.cards.size).toBe(8)
    expect(result.nodes.filter((entry) => entry.kind === 'file')).toHaveLength(0)
    expect(result.steps).toEqual([
      'root', 'earlier', 'nested-noise', 'later', 'noise', 'imports', 'contract',
    ].map((id) => reviewCanvasSectionNodeId('a', id)).concat(reviewCanvasSectionNodeId('b', 'b-root')))
    const layout = computeReviewCanvasLayout(result.nodes)
    expect(layout.edges.find((edge) => edge.childId === reviewCanvasSectionNodeId('a', 'earlier'))?.explanation)
      .toBe('Read earlier first')
    expect(result.fileNodeIds).toEqual([reviewCanvasSectionNodeId('a', 'root'), reviewCanvasSectionNodeId('b', 'b-root')])
  })

  it.each(['0.1x'] as const)('aggregates mixed folded kinds into one chip per visible parent at %s', (density) => {
    const analysis = plan()
    const state = computeReviewDensity(analysis, density)
    expect(state.foldGroups).toHaveLength(2)
    expect(state.foldedCount).toBe(3)
    const root = state.foldGroups.find((group) => group.parentNodeId?.kind === 'section' && group.parentNodeId.sectionId === 'root')!
    expect(root.nodeIds).toHaveLength(2)
    expect(root.sectionCount).toBe(2)
    expect(root.changedLineCount).toBe(4)
    expect(state.visibleSections.get('a')?.some((section) => section.id === 'contract')).toBe(true)
    const expanded = computeReviewDensity(analysis, density, expansionKeysByStackId(analysis, root.nodeIds))
    expect(expanded.foldGroups).toHaveLength(1)
    expect(expanded.foldedCount).toBe(1)
    const all = computeReviewDensity(analysis, '10x')
    expect(all.visibleCount).toBeGreaterThan(5)
    expect(all.foldGroups).toHaveLength(0)
    const canvas = constellation(analysis, density)
    const chip = canvas.nodes.find((entry) => entry.id === `fold:${root.id}`)!
    expect(chip.parentId).toBe(reviewCanvasSectionNodeId('a', 'root'))
  })

  it('merges hidden sections and child-file sections under their visible canvas parent and unfolds them all', () => {
    const analysis = plan()
    const first = analysis.stacks[0]!
    const changed: ReviewAnalysis = {
      ...analysis,
      stacks: [{ ...first, fileIds: ['a', 'b'] }],
      fileTree: [{ stackId: first.id, tree: { branches: [
        { parentId: 'a', childId: 'b', order: 0, explanation: 'Supporting file' },
      ] } }],
      files: analysis.files.map((file) => {
        if (file.id !== 'b') return file
        const root = file.sectionTree!.sections[0]!
        return {
          ...file,
          reviewPriority: 'skim' as const,
          sectionTree: { sections: [
            { ...root, reviewPriority: 'skim' as const },
            { ...root, id: 'b-child', reviewPriority: 'skim' as const },
          ], branches: [] },
        }
      }),
    }
    const state = computeReviewDensity(changed, '0.1x')
    expect(state.visibleCount).toBe(4)
    expect(state.foldedCount).toBe(5)
    const result = constellation(changed, '0.1x')
    const parentId = reviewCanvasSectionNodeId('a', 'root')
    const chips = result.nodes.filter((node) => node.kind === 'fold' && node.parentId === parentId)
    expect(chips).toHaveLength(1)
    const chip = result.cards.get(chips[0]!.id)!
    expect(chip.kind).toBe('fold')
    if (chip.kind !== 'fold') throw new Error('Missing aggregate chip')
    expect(chip.group.sectionCount).toBe(4)
    expect(chip.group.changedLineCount).toBe(8)
    expect(chip.group.nodeIds).toHaveLength(4)
    expect(chip.group.nodeIds.every((node) => node.kind === 'section')).toBe(true)
    expect(result.cards.size).toBe(result.nodes.length)
    const expanded = computeReviewDensity(changed, '0.1x', expansionKeysByStackId(changed, chip.group.nodeIds))
    expect(expanded.visibleFileIds.has('b')).toBe(true)
    expect(expanded.visibleSections.get('b')).toHaveLength(2)
    expect(expanded.foldedCount).toBe(1)
    expect(expanded.visibleCount).toBe(8)
    const all = computeReviewDensity(changed, '10x')
    expect(all.visibleCount).toBe(9)
    expect(all.foldedCount).toBe(0)
    const reversed = buildReviewConstellation(changed, state.visibleFiles, state.visibleSections, [...state.foldGroups].reverse(), null)
    const reversedChip = reversed.cards.get(chip.id)
    expect(reversedChip?.kind).toBe('fold')
    if (reversedChip?.kind !== 'fold') throw new Error('Missing stable aggregate chip')
    expect(reversedChip.group.sectionCount).toBe(chip.group.sectionCount)
    expect(reversed.cards.size).toBe(reversed.nodes.length)
  })

  it('uses one fold chip when every section of a visible file is hidden', () => {
    const analysis = plan()
    const folded: ReviewAnalysis = {
      ...analysis,
      files: analysis.files.map((file) => ({
        ...file,
        sectionTree: file.sectionTree === null ? null : {
          ...file.sectionTree,
          sections: file.sectionTree.sections.map((section) => ({ ...section, reviewPriority: 'skim' as const })),
        },
      })),
    }
    const result = constellation(folded, '1x')
    expect(result.nodes).toHaveLength(2)
    expect(result.nodes.every((entry) => entry.kind === 'fold' && entry.parentId === null)).toBe(true)
    expect(result.steps).toHaveLength(0)
  })

  it('attaches descendants through folded intermediate sections to the nearest visible ancestor', () => {
    const analysis = plan()
    const changed: ReviewAnalysis = {
      ...analysis,
      files: analysis.files.map((file) => ({
        ...file,
        sectionTree: file.sectionTree === null ? null : {
          ...file.sectionTree,
          sections: file.sectionTree.sections.map((section) => ({
            ...section,
            reviewPriority: section.id === 'earlier' ? 'skim' as const
              : section.id === 'nested-noise' ? 'primary' as const : section.reviewPriority,
          })),
        },
      })),
    }
    const result = constellation(changed, '0.1x')
    expect(result.nodes.length).toBeGreaterThan(3)
    const descendant = result.nodes.find((entry) => entry.id === reviewCanvasSectionNodeId('a', 'nested-noise'))!
    expect(descendant.parentId).toBe(reviewCanvasSectionNodeId('a', 'root'))
    const scoped = computeReviewDensity(changed, '0.1x')
    const firstStack = buildReviewConstellation(changed, scoped.visibleFiles, scoped.visibleSections, scoped.foldGroups, 'first')
    expect(firstStack.nodes.length).toBeGreaterThan(1)
    expect(firstStack.nodes.every((entry) => entry.stackId === 'first')).toBe(true)
  })

  it('resolves a hidden selection through hidden parents to its nearest visible ancestor', () => {
    const nodes = [node('root', null, 0), node('middle', 'root', 1), node('leaf', 'middle', 2)]
    expect(reviewSelectionFallback('leaf', nodes, new Set(['root', 'middle']))).toBe('middle')
    expect(reviewSelectionFallback('leaf', nodes, new Set(['root']))).toBe('root')
    expect(reviewSelectionFallback('root', nodes, new Set(['root']))).toBe('root')
    expect(reviewSelectionFallback('leaf', nodes, new Set())).toBeNull()
    expect(reviewSelectionFallback(null, nodes, new Set(['root']))).toBeNull()
  })

  it('lists source cards by file and line instead of review branch order', () => {
    const inputs = [
      { ...node('later-source', null, 0), sourceOrder: 2 },
      { ...node('first-source', null, 1), sourceOrder: 0 },
      { ...node('middle-source', null, 2), sourceOrder: 1 },
    ]
    const layout = computeReviewSourceLayout(inputs)
    expect(layout.nodes.map((entry) => entry.id)).toEqual(['first-source', 'middle-source', 'later-source'])
    expect(layout.nodes[1]!.y).toBeGreaterThan(layout.nodes[0]!.y + layout.nodes[0]!.height)
    expect(layout.edges).toHaveLength(0)
  })
})

function sectionlessParentPlan(): ReviewAnalysis {
  const base = plan()
  const child = base.files.find((file) => file.id === 'b')
  if (child === undefined) throw new Error('fixture file b')
  return {
    ...base,
    stacks: [reviewStack({ id: 'only', title: 'Only', explanation: 'Only', fileIds: ['parent', 'b'] })],
    files: [child, { ...child, id: 'parent', path: 'parent.ts', sectionTree: null }],
    fileTree: [{ stackId: 'only', tree: { branches: [
      { parentId: 'parent', childId: 'b', order: 0, explanation: 'Parent leads to b' },
    ] } }],
  }
}

describe('files without sections', () => {
  it('keeps a section-less parent file listed before its sectioned child', () => {
    const analysis = sectionlessParentPlan()
    const built = constellation(analysis, '10x')
    const parentId = reviewCanvasFileNodeId('parent')
    expect(built.fileNodeIds).toEqual([parentId, reviewCanvasSectionNodeId('b', 'b-root')])
    expect(built.cards.get(parentId)?.kind).toBe('file')
    expect(built.nodes.find((entry) => entry.id === reviewCanvasSectionNodeId('b', 'b-root'))?.parentId).toBe(parentId)
  })

  it('renders the section context of that parent file', () => {
    const analysis = sectionlessParentPlan()
    const wrapper = mount(GcReviewSectionContext, { props: { analysis, nodeId: { kind: 'file', fileId: 'parent' } } })
    expect(wrapper.find('[data-review-section-context]').text()).toContain('parent.ts')
    expect(wrapper.text()).toContain('b-root')
  })
})
