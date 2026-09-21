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

  it('never overlaps two nodes that share a row', () => {
    const layout = computeReviewCanvasLayout(inputs())
    const rows = new Map<number, { x: number; width: number }[]>()
    for (const node of layout.nodes) {
      const row = rows.get(node.depth) ?? []
      row.push({ x: node.x, width: node.width })
      rows.set(node.depth, row)
    }
    expect(rows.size).toBeGreaterThan(1)
    let compared = 0
    for (const row of rows.values()) {
      const sorted = [...row].sort((left, right) => left.x - right.x)
      for (let index = 1; index < sorted.length; index += 1) {
        const previous = sorted[index - 1]
        const current = sorted[index]
        if (previous === undefined || current === undefined) continue
        expect(current.x).toBeGreaterThanOrEqual(previous.x + previous.width)
        compared += 1
      }
    }
    expect(compared).toBeGreaterThan(0)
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

    const rows = new Map<number, { x: number; width: number }[]>()
    for (const node of after.nodes) {
      const row = rows.get(node.depth) ?? []
      row.push({ x: node.x, width: node.width })
      rows.set(node.depth, row)
    }
    expect(rows.size).toBeGreaterThan(1)
    let compared = 0
    for (const row of rows.values()) {
      const sorted = [...row].sort((left, right) => left.x - right.x)
      for (let index = 1; index < sorted.length; index += 1) {
        const previous = sorted[index - 1]
        const current = sorted[index]
        if (previous === undefined || current === undefined) continue
        expect(current.x).toBeGreaterThanOrEqual(previous.x + previous.width)
        compared += 1
      }
    }
    expect(compared).toBeGreaterThan(0)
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
