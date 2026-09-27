import { describe, expect, it } from 'vitest'

import { useReviewDensity } from '@/composables/useReviewDensity'
import {
  buildReviewConstellation,
  computeReviewCanvasLayout,
  reviewCanvasFileNodeId,
  reviewCanvasSectionNodeId,
} from '@/composables/useReviewConstellationLayout'
import type { ReviewCanvasNodeInput, ReviewCanvasNodeSizes } from '@/composables/useReviewConstellationLayout'
import {
  REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX,
  REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX,
  REVIEW_CANVAS_MAX_RELATION_EDGES,
  REVIEW_CANVAS_PADDING_PX,
} from '@/constants/reviewCanvas'
import { REVIEW_RELATION_KIND_WEIGHTS } from '@/constants/reviewOrder'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'
import type {
  ReviewAnalysis,
  ReviewChangeKind,
  ReviewDensity,
  ReviewPriority,
  ReviewRelation,
  ReviewRelationKind,
} from '@/types/generated/bindings'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)

type SectionSpec = readonly [string, ReviewPriority, ReviewChangeKind]

function range(path: string) {
  return { filePath: path, side: 'new' as const, lineStart: 1, lineEnd: 3, baseOid, headOid, contextHash: digest, targetHash: digest }
}

function file(id: string, reviewPriority: ReviewPriority, changeKind: ReviewChangeKind, sections: readonly SectionSpec[], branches: readonly { parentId: string; childId: string; order: number }[] = []) {
  const path = `src/${id}.ts`
  return {
    id,
    path,
    previousPath: null,
    reviewPriority,
    changeKind,
    explanation: `The ${id} change.`,
    lineCoverage: { kind: 'complete' as const },
    sectionTree: sections.length === 0 ? null : {
      sections: sections.map(([sectionId, priority, kind]) => ({
        id: sectionId,
        title: sectionId,
        reviewPriority: priority,
        changeKind: kind,
        explanation: `Inspect ${sectionId}.`,
        changedLineRanges: [range(path)],
      })),
      branches: branches.map((branch) => ({ ...branch, explanation: `${branch.parentId} leads to ${branch.childId}` })),
    },
  }
}

function analysis(): ReviewAnalysis {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pull-request-1', baseOid, headOid },
    intent: 'Confirm the request path.',
    summary: 'Inspect the runtime change, then its generated output.',
    confidence: null,
    stacks: [
      { id: 'request-path', title: 'Request path', explanation: 'Runtime first.', fileIds: ['runtime'] },
      { id: 'support', title: 'Support', explanation: 'Everything else.', fileIds: ['generated', 'docs'] },
    ],
    files: [
      file('runtime', 'primary', 'runtime', [['handler', 'primary', 'runtime'], ['guard', 'primary', 'runtime'], ['imports', 'skim', 'imports']], [{ parentId: 'handler', childId: 'guard', order: 0 }]),
      file('generated', 'skim', 'generated', [['bundle', 'skim', 'generated']]),
      file('docs', 'secondary', 'docs', [['readme', 'secondary', 'docs']]),
    ],
    fileTree: [{ stackId: 'request-path', tree: { branches: [] } }],
  })
}

function constellationAt(
  density: ReviewDensity,
  selectedStackId: string | null = null,
  nodeSizes: ReviewCanvasNodeSizes = new Map(),
) {
  const plan = analysis()
  const view = useReviewDensity(() => plan, () => density, () => [])
  return buildReviewConstellation(
    plan,
    view.visibleFiles.value,
    view.visibleSections.value,
    view.foldGroups.value,
    selectedStackId,
    nodeSizes,
  )
}

describe('buildReviewConstellation', () => {
  it('roots every visible file and hangs each visible section beneath it', () => {
    const plan = analysis()
    const view = useReviewDensity(() => plan, () => '10x', () => [])
    const visibleFileCount = view.visibleFiles.value.length
    const visibleSectionCount = [...view.visibleSections.value.values()].reduce((total, sections) => total + sections.length, 0)
    expect(visibleFileCount).toBeGreaterThan(0)
    expect(visibleSectionCount).toBeGreaterThan(visibleFileCount)

    const constellation = buildReviewConstellation(plan, view.visibleFiles.value, view.visibleSections.value, view.foldGroups.value, null)
    const fileNodes = constellation.nodes.filter((node) => node.kind === 'file')
    const sectionNodes = constellation.nodes.filter((node) => node.kind === 'section')
    expect(fileNodes).toHaveLength(visibleFileCount)
    expect(sectionNodes).toHaveLength(visibleSectionCount)
    expect(constellation.steps).toHaveLength(sectionNodes.length)
    expect(constellation.fileNodeIds).toHaveLength(fileNodes.length)
    expect(fileNodes.every((node) => node.parentId === null)).toBe(true)
    expect(sectionNodes.every((node) => node.parentId !== null)).toBe(true)
    expect(constellation.cards.size).toBe(constellation.nodes.length)
  })

  it('nests a branch child under its parent section when both are visible', () => {
    const constellation = constellationAt('10x')
    const guard = constellation.nodes.find((node) => node.id === reviewCanvasSectionNodeId('runtime', 'guard'))
    expect(guard).toBeDefined()
    expect(guard?.parentId).toBe(reviewCanvasSectionNodeId('runtime', 'handler'))
  })

  it('keeps only the selected stack files', () => {
    const everything = constellationAt('10x')
    const scoped = constellationAt('10x', 'request-path')
    const scopedFiles = scoped.nodes.filter((node) => node.kind === 'file')
    expect(everything.nodes.filter((node) => node.kind === 'file').length).toBeGreaterThan(scopedFiles.length)
    expect(scopedFiles).toHaveLength(1)
    expect(scopedFiles[0]?.id).toBe(reviewCanvasFileNodeId('runtime'))
  })

  it('previews the first hidden title on a fold card', () => {
    const folded = constellationAt('0.1x')
    const foldCards = [...folded.cards.values()].filter((card) => card.kind === 'fold')
    expect(foldCards.length).toBeGreaterThan(0)
    expect(foldCards.every((card) => card.kind !== 'fold' || card.previewTitle !== null)).toBe(true)
  })
})

function expectNoOverlappingCards(nodes: readonly { x: number; y: number; width: number; height: number }[]): void {
  expect(nodes.length).toBeGreaterThan(1)
  let compared = 0
  let overlaps = 0
  for (let index = 0; index < nodes.length; index += 1) {
    const left = nodes[index]
    if (left === undefined) throw new Error('Missing left card')
    for (const right of nodes.slice(index + 1)) {
      if (left.x < right.x + right.width && right.x < left.x + left.width
        && left.y < right.y + right.height && right.y < left.y + left.height) overlaps += 1
      compared += 1
    }
  }
  expect(compared).toBeGreaterThan(0)
  expect(overlaps).toBe(0)
}

describe('computeReviewCanvasLayout', () => {
  function inputs(): readonly ReviewCanvasNodeInput[] {
    return constellationAt('10x').nodes
  }

  it('places every node and draws one edge per parented node', () => {
    const nodes = inputs()
    expect(nodes.length).toBeGreaterThan(0)
    const layout = computeReviewCanvasLayout(nodes)
    expect(layout.nodes).toHaveLength(nodes.length)
    expect(layout.edges).toHaveLength(nodes.filter((node) => node.parentId !== null).length)
    const placed = new Set(layout.nodes.map((node) => node.id))
    expect(layout.edges.every((edge) => placed.has(edge.parentId) && placed.has(edge.childId))).toBe(true)
  })

  it('lays rows out top to bottom so a child never sits above its parent', () => {
    const layout = computeReviewCanvasLayout(inputs())
    const byId = new Map(layout.nodes.map((node) => [node.id, node]))
    const parented = layout.nodes.filter((node) => node.parentId !== null)
    expect(parented.length).toBeGreaterThan(0)
    for (const node of parented) {
      const parent = byId.get(node.parentId ?? '')
      expect(parent).toBeDefined()
      if (parent === undefined) continue
      expect(node.depth).toBe(parent.depth + 1)
      expect(node.y).toBeGreaterThan(parent.y + parent.height)
    }
    expect(Math.min(...layout.nodes.map((node) => node.y))).toBe(REVIEW_CANVAS_PADDING_PX)
  })

  it('never overlaps any pair of cards across rows or columns', () => {
    const layout = computeReviewCanvasLayout(inputs())
    expectNoOverlappingCards(layout.nodes)
  })

  it('reflows neighbours instead of overlapping when a node expands', () => {
    const handlerId = reviewCanvasSectionNodeId('runtime', 'handler')
    const before = computeReviewCanvasLayout(inputs())
    expect(before.nodes.some((node) => node.id === handlerId)).toBe(true)
    const sizes = new Map([[handlerId, {
      width: REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX,
      height: REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX,
    }]])
    const after = computeReviewCanvasLayout(constellationAt('10x', null, sizes).nodes)
    expect(after.nodes).toHaveLength(before.nodes.length)
    const grown = after.nodes.find((node) => node.id === handlerId)
    expect(grown?.width).toBe(REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX)
    expect(grown?.height).toBe(REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX)
    expect(after.width).toBeGreaterThan(before.width)
    expect(after.height).toBeGreaterThan(before.height)

    expectNoOverlappingCards(after.nodes)
  })

  it('is deterministic for the same inputs', () => {
    const nodes = inputs()
    expect(JSON.stringify(computeReviewCanvasLayout(nodes))).toBe(JSON.stringify(computeReviewCanvasLayout(nodes)))
  })

  it('returns an empty layout for no nodes', () => {
    expect(computeReviewCanvasLayout([])).toEqual({ nodes: [], edges: [], relationEdges: [], width: 0, height: 0 })
  })
})

const RELATION_ACCEPTANCE_NODE_FLOOR = 20
const RELATION_ACCEPTANCE_EDGE_FLOOR = 15
const RELATION_FIXTURE_NODE_COUNT = 26
const RELATION_FIXTURE_RELATION_COUNT = 21
const RELATION_FIXTURE_KINDS: readonly ReviewRelationKind[] = [
  'symbolDefUse',
  'moduleImport',
  'testSubject',
  'generatedFrom',
  'configConsumer',
  'siblingPath',
]

function relationFixtureFileId(index: number): string {
  return `relation-file-${index}`
}

function relationFixtureAnalysis(relationCount: number, danglingEndpoint: boolean): ReviewAnalysis {
  const files = Array.from({ length: RELATION_FIXTURE_NODE_COUNT }, (_, index) => file(relationFixtureFileId(index), 'skim', 'runtime', []))
  const pairs: (readonly [number, number])[] = []
  for (let from = 0; from < RELATION_FIXTURE_NODE_COUNT; from += 1) {
    for (let to = from + 1; to < RELATION_FIXTURE_NODE_COUNT; to += 1) pairs.push([from, to])
  }
  const relations: ReviewRelation[] = []
  let cursor = 0
  while (relations.length < relationCount) {
    const pair = pairs[cursor % pairs.length]
    const kind = RELATION_FIXTURE_KINDS[cursor % RELATION_FIXTURE_KINDS.length]
    if (pair === undefined || kind === undefined) break
    relations.push({
      fromNodeId: { kind: 'file', fileId: relationFixtureFileId(pair[0]) },
      toNodeId: { kind: 'file', fileId: relationFixtureFileId(pair[1]) },
      kind,
      weight: REVIEW_RELATION_KIND_WEIGHTS[kind],
      evidence: { kind: 'sharedSymbol', symbol: `symbol-${cursor}` },
    })
    cursor += 1
  }
  if (danglingEndpoint) {
    relations.push({
      fromNodeId: { kind: 'file', fileId: relationFixtureFileId(0) },
      toNodeId: { kind: 'file', fileId: 'relation-file-missing' },
      kind: 'moduleImport',
      weight: REVIEW_RELATION_KIND_WEIGHTS.moduleImport,
      evidence: { kind: 'importSpecifier', specifier: './missing' },
    })
  }
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pull-request-1', baseOid, headOid },
    intent: 'Exercise relation edges.',
    summary: 'A densely connected fixture.',
    confidence: null,
    stacks: [{ id: 'relation-stack', title: 'Relation stack', explanation: 'All files.', fileIds: files.map((current) => current.id) }],
    files,
    fileTree: [{ stackId: 'relation-stack', tree: { branches: [] } }],
    relations,
  })
}

function relationConstellation(plan: ReviewAnalysis) {
  const view = useReviewDensity(() => plan, () => '10x', () => [])
  return buildReviewConstellation(plan, view.visibleFiles.value, view.visibleSections.value, view.foldGroups.value, null)
}

describe('review relation edges', () => {
  it('draws relation edges for a fixture with runtime-measured node and relation populations', () => {
    const plan = relationFixtureAnalysis(RELATION_FIXTURE_RELATION_COUNT, false)
    expect(plan.files.length).toBeGreaterThanOrEqual(RELATION_ACCEPTANCE_NODE_FLOOR)
    expect(plan.relations.length).toBeGreaterThanOrEqual(RELATION_ACCEPTANCE_EDGE_FLOOR)

    const constellation = relationConstellation(plan)
    expect(constellation.nodes.length).toBeGreaterThanOrEqual(RELATION_ACCEPTANCE_NODE_FLOOR)
    expect(constellation.relations.length).toBeGreaterThanOrEqual(RELATION_ACCEPTANCE_EDGE_FLOOR)
    expect(constellation.droppedRelationCount).toBe(0)

    const layout = computeReviewCanvasLayout(constellation.nodes, constellation.relations)
    expect(layout.relationEdges.length).toBeGreaterThanOrEqual(RELATION_ACCEPTANCE_EDGE_FLOOR)
  })

  it('produces identical relation edges and counts regardless of relation input order', () => {
    const plan = relationFixtureAnalysis(RELATION_FIXTURE_RELATION_COUNT, false)
    const forward = relationConstellation(plan)
    const reversedPlan: ReviewAnalysis = { ...plan, relations: [...plan.relations].reverse() }
    const backward = relationConstellation(reversedPlan)
    expect(backward.relations).toEqual(forward.relations)
    expect(backward.droppedRelationCount).toBe(forward.droppedRelationCount)
    expect(backward.overflowRelationCount).toBe(forward.overflowRelationCount)
  })

  it('drops and counts a relation whose endpoint node is absent, without drawing it', () => {
    const plan = relationFixtureAnalysis(5, true)
    const constellation = relationConstellation(plan)
    expect(constellation.droppedRelationCount).toBeGreaterThanOrEqual(1)
    const missingNodeId = reviewCanvasFileNodeId('relation-file-missing')
    expect(constellation.relations.some((relation) => relation.fromId === missingNodeId || relation.toId === missingNodeId)).toBe(false)
  })

  it('bounds rendered relation edges at REVIEW_CANVAS_MAX_RELATION_EDGES and reports the overflow', () => {
    const requested = REVIEW_CANVAS_MAX_RELATION_EDGES + 25
    const plan = relationFixtureAnalysis(requested, false)
    expect(plan.relations.length).toBe(requested)
    const constellation = relationConstellation(plan)
    expect(constellation.droppedRelationCount).toBe(0)
    expect(constellation.relations.length).toBe(REVIEW_CANVAS_MAX_RELATION_EDGES)
    expect(constellation.overflowRelationCount).toBe(requested - REVIEW_CANVAS_MAX_RELATION_EDGES)
  })
})

const LARGE_STACK_COUNT = 8
const LARGE_FILES_PER_STACK = 30
const LARGE_SECTION_VARIANTS = 4

function largeStackPlan(): ReviewAnalysis {
  const fixture = analysis()
  const files = Array.from({ length: LARGE_FILES_PER_STACK }, (_, fileIndex) =>
    Array.from({ length: LARGE_STACK_COUNT }, (_, stackIndex) => {
      const id = `stack-${stackIndex}-file-${fileIndex}`
      const sections: SectionSpec[] = Array.from({ length: fileIndex % LARGE_SECTION_VARIANTS + 1 }, (_, sectionIndex) =>
        [`section-${sectionIndex}`, 'primary', 'runtime'])
      return file(id, fileIndex === 0 ? 'skim' : 'primary', 'runtime', sections,
        sections.length > 1 ? [{ parentId: 'section-0', childId: 'section-1', order: 0 }] : [])
    })).flat()
  const stacks = Array.from({ length: LARGE_STACK_COUNT }, (_, index) => ({
    id: `stack-${index}`,
    title: `Stack ${index}`,
    explanation: 'One independent review tree.',
    fileIds: Array.from({ length: LARGE_FILES_PER_STACK }, (_, fileIndex) => `stack-${index}-file-${fileIndex}`),
  }))
  return reviewAnalysis({
    ...fixture,
    files,
    stacks,
    fileTree: stacks.map((stack) => ({
      stackId: stack.id,
      tree: {
        branches: stack.fileIds.slice(1).map((childId, index) => ({
          parentId: `${stack.id}-file-0`, childId, order: index, explanation: 'Child of the folded root.',
        })),
      },
    })),
  })
}

describe('compact stack traversal regressions', () => {
  it.each(['1x', '10x'] as const)('bounds the aspect of 240 files at %s with disjoint contiguous stacks', (density) => {
    const plan = largeStackPlan()
    expect(plan.files.length).toBeGreaterThan(200)
    expect(plan.stacks.length).toBeGreaterThan(5)
    const view = useReviewDensity(() => plan, () => density, () => [])
    if (density === '1x') expect(view.foldGroups.value.length).toBeGreaterThan(0)
    const constellation = buildReviewConstellation(plan, view.visibleFiles.value, view.visibleSections.value, view.foldGroups.value, null)
    const layout = computeReviewCanvasLayout(constellation.nodes)
    expect(layout.nodes.length).toBeGreaterThan(500)
    expect(Math.max(layout.width / layout.height, layout.height / layout.width)).toBeLessThan(3)
    expectNoOverlappingCards(layout.nodes)
    const stackBounds = plan.stacks.map((stack) => {
      const members = layout.nodes.filter((node) => node.stackId === stack.id)
      expect(members.length).toBeGreaterThan(50)
      const indexes = members.map((node) => layout.nodes.indexOf(node))
      expect(Math.max(...indexes) - Math.min(...indexes) + 1).toBe(members.length)
      const x = Math.min(...members.map((node) => node.x))
      const y = Math.min(...members.map((node) => node.y))
      for (let index = 1; index < members.length; index += 1) {
        const previous = members[index - 1]
        const current = members[index]
        if (previous === undefined || current === undefined) throw new Error('Missing traversal card')
        expect(current.x).toBeGreaterThanOrEqual(previous.x)
        if (current.x === previous.x) expect(current.y).toBeGreaterThan(previous.y)
      }
      return {
        x, y,
        width: Math.max(...members.map((node) => node.x + node.width)) - x,
        height: Math.max(...members.map((node) => node.y + node.height)) - y,
      }
    })
    expectNoOverlappingCards(stackBounds)
    expect(constellation.steps).toEqual(layout.nodes.filter((node) => node.kind === 'section').map((node) => node.id))
    expect(constellation.fileNodeIds).toEqual(layout.nodes.filter((node) => node.kind === 'file').map((node) => node.id))
    const scoped = buildReviewConstellation(plan, view.visibleFiles.value, view.visibleSections.value, view.foldGroups.value, 'stack-0')
    const scopedLayout = computeReviewCanvasLayout(scoped.nodes)
    expect(scopedLayout.nodes.length).toBeGreaterThan(50)
    expect(Math.max(scopedLayout.width / scopedLayout.height, scopedLayout.height / scopedLayout.width)).toBeLessThan(3)
  })

  it('routes active relations around every card across columns and wrapped stack rows', () => {
    const plan = largeStackPlan()
    const view = useReviewDensity(() => plan, () => '10x', () => [])
    const constellation = buildReviewConstellation(plan, view.visibleFiles.value, view.visibleSections.value, [], null,
      new Map([[reviewCanvasFileNodeId(plan.files[0]!.id), {
        width: REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX, height: REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX,
      }]]))
    const focus = constellation.nodes[0]!
    expect(constellation.nodes.length).toBeGreaterThan(500)
    const relations = constellation.nodes.slice(1).map((node) => ({
      id: `focused-${node.id}`, fromId: focus.id, toId: node.id, kind: 'symbolDefUse' as const,
    }))
    const layout = computeReviewCanvasLayout(constellation.nodes, relations)
    expect(layout.relationEdges.length).toBe(relations.length)
    expect(layout.relationEdges.length).toBeGreaterThan(500)
    const roots = layout.nodes.filter((node) => node.parentId === null)
    expect(new Set(roots.map((node) => node.y)).size).toBeGreaterThan(1)
    let checkedSegments = 0
    const crossings: string[] = []
    for (const edge of layout.relationEdges) {
      const tokens = edge.path.split(' ')
      let x = Number(tokens[1])
      let y = Number(tokens[2])
      expect(tokens[0]).toBe('M')
      for (let index = 3; index < tokens.length; index += 2) {
        const command = tokens[index]
        expect(['H', 'V']).toContain(command)
        const value = Number(tokens[index + 1])
        const nextX = command === 'H' ? value : x
        const nextY = command === 'V' ? value : y
        for (const card of layout.nodes) {
          const intersects = command === 'H'
            ? y > card.y && y < card.y + card.height
              && Math.max(x, nextX) > card.x && Math.min(x, nextX) < card.x + card.width
            : x > card.x && x < card.x + card.width
              && Math.max(y, nextY) > card.y && Math.min(y, nextY) < card.y + card.height
          if (intersects) crossings.push(`${edge.id} crosses ${card.id}`)
        }
        checkedSegments += 1
        x = nextX
        y = nextY
      }
    }
    expect(checkedSegments).toBeGreaterThan(layout.relationEdges.length)
    expect(crossings).toEqual([])
  })

  it('derives steps from the drawn preorder instead of source file and section arrays', () => {
    const plan = analysis()
    const runtime = plan.files.find((entry) => entry.id === 'runtime')
    if (runtime?.sectionTree === null || runtime?.sectionTree === undefined) throw new Error('Missing runtime tree')
    const handler = runtime.sectionTree.sections.find((section) => section.id === 'handler')
    const guard = runtime.sectionTree.sections.find((section) => section.id === 'guard')
    const imports = runtime.sectionTree.sections.find((section) => section.id === 'imports')
    if (handler === undefined || guard === undefined || imports === undefined) throw new Error('Missing runtime sections')
    const sections = new Map([['runtime', [imports, guard, handler]]])
    const constellation = buildReviewConstellation(plan, [...plan.files].reverse(), sections, [], null)
    expect(constellation.steps).toEqual([
      reviewCanvasSectionNodeId('runtime', 'handler'),
      reviewCanvasSectionNodeId('runtime', 'guard'),
      reviewCanvasSectionNodeId('runtime', 'imports'),
    ])
    expect(constellation.fileNodeIds).toEqual(['runtime', 'generated', 'docs'].map(reviewCanvasFileNodeId))
    const layout = computeReviewCanvasLayout(constellation.nodes)
    const roots = layout.nodes.filter((node) => node.parentId === null)
    expect(roots.length).toBeGreaterThan(1)
    expect(roots.every((node) => node.depth === 0)).toBe(true)
  })

  it.each([false, true])('preserves branch order and finishes parent sections before child files with root folded=%s', (foldedRoot) => {
    const plan = reviewAnalysis({
      ...analysis(),
      stacks: [{ id: 'ordered-stack', title: 'Ordered stack', explanation: 'Branch order wins.', fileIds: ['root', 'rank-first', 'branch-first'] }],
      files: [
        file('root', foldedRoot ? 'skim' : 'primary', 'runtime', [
          ['entry', 'primary', 'runtime'], ['rank-first-section', 'primary', 'runtime'], ['branch-first-section', 'primary', 'runtime'],
        ], [
          { parentId: 'entry', childId: 'branch-first-section', order: 0 },
          { parentId: 'entry', childId: 'rank-first-section', order: 1 },
        ]),
        file('rank-first', 'primary', 'runtime', [['body', 'primary', 'runtime']]),
        file('branch-first', 'primary', 'runtime', [['body', 'primary', 'runtime']]),
      ],
      fileTree: [{ stackId: 'ordered-stack', tree: { branches: [
        { parentId: 'root', childId: 'branch-first', order: 0, explanation: 'First branch.' },
        { parentId: 'root', childId: 'rank-first', order: 1, explanation: 'Second branch.' },
      ] } }],
    })
    const view = useReviewDensity(() => plan, () => '1x', () => [])
    const constellation = buildReviewConstellation(plan, view.visibleFiles.value, view.visibleSections.value, view.foldGroups.value, null)
    expect(constellation.fileNodeIds.length).toBeGreaterThan(1)
    expect(constellation.fileNodeIds).toEqual((foldedRoot
      ? ['branch-first', 'rank-first'] : ['root', 'branch-first', 'rank-first']).map(reviewCanvasFileNodeId))
    const parentSteps = foldedRoot ? [] : ['entry', 'branch-first-section', 'rank-first-section']
      .map((id) => reviewCanvasSectionNodeId('root', id))
    expect(constellation.steps).toEqual([
      ...parentSteps,
      reviewCanvasSectionNodeId('branch-first', 'body'),
      reviewCanvasSectionNodeId('rank-first', 'body'),
    ])
    expect(computeReviewCanvasLayout(constellation.nodes).nodes.filter((node) => node.kind === 'section')
      .map((node) => node.id)).toEqual(constellation.steps)
  })

  it('keeps descendants of folded intermediate files and sections under the nearest visible ancestor', () => {
    const plan = reviewAnalysis({
      ...analysis(),
      stacks: [{ id: 'folded-stack', title: 'Folded stack', explanation: 'Keep ancestry.', fileIds: ['root', 'sibling', 'hidden', 'descendant'] }],
      files: [
        file('root', 'primary', 'runtime', [
          ['entry', 'primary', 'runtime'], ['sibling-section', 'primary', 'runtime'],
          ['hidden-section', 'skim', 'runtime'], ['descendant-section', 'primary', 'runtime'],
        ], [
          { parentId: 'entry', childId: 'hidden-section', order: 0 },
          { parentId: 'hidden-section', childId: 'descendant-section', order: 0 },
          { parentId: 'entry', childId: 'sibling-section', order: 1 },
        ]),
        file('sibling', 'primary', 'runtime', [['body', 'primary', 'runtime']]),
        file('hidden', 'skim', 'runtime', [['body', 'skim', 'runtime']]),
        file('descendant', 'primary', 'runtime', [['body', 'primary', 'runtime']]),
      ],
      fileTree: [{ stackId: 'folded-stack', tree: { branches: [
        { parentId: 'root', childId: 'hidden', order: 0, explanation: 'First branch.' },
        { parentId: 'hidden', childId: 'descendant', order: 0, explanation: 'Retained descendant.' },
        { parentId: 'root', childId: 'sibling', order: 1, explanation: 'Second branch.' },
      ] } }],
    })
    const view = useReviewDensity(() => plan, () => '1x', () => [])
    expect(view.foldGroups.value.length).toBeGreaterThan(1)
    const constellation = buildReviewConstellation(plan, view.visibleFiles.value, view.visibleSections.value, view.foldGroups.value, null)
    const byId = new Map(constellation.nodes.map((node) => [node.id, node]))
    expect(byId.get(reviewCanvasFileNodeId('descendant'))?.parentId).toBe(reviewCanvasFileNodeId('root'))
    expect(byId.get(reviewCanvasSectionNodeId('root', 'descendant-section'))?.parentId)
      .toBe(reviewCanvasSectionNodeId('root', 'entry'))
    expect(constellation.steps).toEqual([
      ...['entry', 'descendant-section', 'sibling-section'].map((id) => reviewCanvasSectionNodeId('root', id)),
      reviewCanvasSectionNodeId('descendant', 'body'), reviewCanvasSectionNodeId('sibling', 'body'),
    ])
    expect(constellation.fileNodeIds).toEqual(['root', 'descendant', 'sibling'].map(reviewCanvasFileNodeId))
  })
})
