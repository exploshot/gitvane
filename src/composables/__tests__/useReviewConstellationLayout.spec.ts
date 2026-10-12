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
  REVIEW_CANVAS_ARROW_GAP_PX,
  REVIEW_CANVAS_EXPANDED_CARD_MAX_HEIGHT_PX,
  REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX,
  REVIEW_CANVAS_FILE_HEIGHT_PX,
  REVIEW_CANVAS_FILE_WIDTH_PX,
  REVIEW_CANVAS_MAX_RELATION_EDGES,
  REVIEW_CANVAS_PADDING_PX,
} from '@/constants/reviewCanvas'
import { REVIEW_RELATION_KIND_WEIGHTS, REVIEW_ROLE_RANK } from '@/constants/reviewOrder'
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
  const view = useReviewDensity(() => plan, () => density, () => new Map())
  return buildReviewConstellation(
    plan,
    view.visibleFiles.value,
    view.visibleSections.value,
    view.foldGroups.value,
    selectedStackId,
    nodeSizes,
  )
}

const LARGE_CHANGED_RANGE_COUNT = 200_000
const LARGE_CHANGED_RANGE_POPULATION_FLOOR = 150_000

describe('buildReviewConstellation', () => {
  it('orders sections with a changed range set larger than the JavaScript argument limit', () => {
    const source = analysis()
    const target = source.files.find((current) => current.id === 'runtime')
    if (target === undefined || target.sectionTree === null) throw new Error('Missing runtime sections')
    const sectionTree = target.sectionTree
    const sections = sectionTree.sections.map((section) => section.id === 'handler'
      ? { ...section, changedLineRanges: Array.from({ length: LARGE_CHANGED_RANGE_COUNT }, () => range(target.path)) }
      : section)
    const plan: ReviewAnalysis = {
      ...source,
      files: source.files.map((current) => current.id === target.id
        ? { ...current, sectionTree: { ...sectionTree, sections } }
        : current),
    }
    const targetSection = plan.files.find((current) => current.id === target.id)?.sectionTree?.sections
      .find((section) => section.id === 'handler')
    if (targetSection === undefined) throw new Error('Missing handler section')
    expect(targetSection.changedLineRanges.length).toBeGreaterThanOrEqual(LARGE_CHANGED_RANGE_POPULATION_FLOOR)

    const density = useReviewDensity(() => plan, () => '10x', () => new Map())
    const constellation = buildReviewConstellation(
      plan,
      density.visibleFiles.value,
      density.visibleSections.value,
      density.foldGroups.value,
      null,
    )
    expect(constellation.nodes.length).toBeGreaterThan(0)
    expect(constellation.nodes.some((node) => node.id === reviewCanvasSectionNodeId('runtime', 'handler'))).toBe(true)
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

  it('lays children below their parents', () => {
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
  const view = useReviewDensity(() => plan, () => '10x', () => new Map())
  return buildReviewConstellation(plan, view.visibleFiles.value, view.visibleSections.value, view.foldGroups.value, null)
}

describe('review relation edges', () => {
  it('anchors a reverse relation at the nearest card borders', () => {
    const inputs: ReviewCanvasNodeInput[] = [
      { id: 'parent', parentId: null, order: 0, kind: 'file', width: REVIEW_CANVAS_FILE_WIDTH_PX,
        height: REVIEW_CANVAS_FILE_HEIGHT_PX, roleRank: REVIEW_ROLE_RANK.isolated },
      { id: 'child', parentId: 'parent', order: 1, kind: 'file', width: REVIEW_CANVAS_FILE_WIDTH_PX,
        height: REVIEW_CANVAS_FILE_HEIGHT_PX, roleRank: REVIEW_ROLE_RANK.isolated },
    ]
    expect(inputs.length).toBeGreaterThan(0)
    const layout = computeReviewCanvasLayout(inputs,
      [{ id: 'reverse', fromId: 'child', toId: 'parent', kind: 'siblingPath' }])
    const parent = layout.nodes.find((node) => node.id === 'parent')
    const child = layout.nodes.find((node) => node.id === 'child')
    const edge = layout.relationEdges[0]
    expect(layout.relationEdges.length).toBeGreaterThan(0)
    if (parent === undefined || child === undefined || edge === undefined) throw new Error('Missing reverse edge')
    expect(edge.path.startsWith(`M ${child.x + child.width / 2} ${child.y}`)).toBe(true)
    expect(edge.path.endsWith(`V ${parent.y + parent.height}`)).toBe(true)
  })

  it('routes a same-row relation above intervening cards', () => {
    const inputs: ReviewCanvasNodeInput[] = ['first', 'middle', 'last'].map((id, order) => ({
      id, parentId: null, order, kind: 'file', width: REVIEW_CANVAS_FILE_WIDTH_PX,
      height: REVIEW_CANVAS_FILE_HEIGHT_PX, roleRank: REVIEW_ROLE_RANK.isolated,
    }))
    const layout = computeReviewCanvasLayout(inputs, [{ id: 'first-last', fromId: 'first', toId: 'last', kind: 'siblingPath' }])
    const middle = layout.nodes.find(node => node.id === 'middle')
    const edge = layout.relationEdges[0]
    expect(layout.nodes).toHaveLength(inputs.length)
    expect(layout.relationEdges).toHaveLength(1)
    if (middle === undefined || edge === undefined) throw new Error('The route fixture is incomplete')
    expect(edge.path).toContain(`V ${middle.y - REVIEW_CANVAS_ARROW_GAP_PX} H `)
  })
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
