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
  REVIEW_CANVAS_PADDING_PX,
} from '@/constants/reviewCanvas'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnalysis, ReviewChangeKind, ReviewDensity, ReviewPriority } from '@/types/generated/bindings'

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
    expect(computeReviewCanvasLayout([])).toEqual({ nodes: [], edges: [], width: 0, height: 0 })
  })
})
