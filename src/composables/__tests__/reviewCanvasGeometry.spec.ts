import { describe, expect, it } from 'vitest'
import { computeReviewCanvasLayout, computeReviewSourceLayout, reviewCanvasFileNodeId } from '@/composables/reviewCanvasGeometry'
import type { ReviewCanvasNodeInput } from '@/composables/reviewCanvasGeometry'
import { REVIEW_CANVAS_ARROW_GAP_PX, REVIEW_CANVAS_EDGE_LABEL_CHAR_WIDTH_PX, REVIEW_CANVAS_EDGE_LABEL_PADDING_PX } from '@/constants/reviewCanvas'

const nodes: ReviewCanvasNodeInput[] = [
  { id: reviewCanvasFileNodeId('parent'), parentId: null, order: 0, kind: 'file', width: 100, height: 50, roleRank: 0 },
  { id: reviewCanvasFileNodeId('child'), parentId: reviewCanvasFileNodeId('parent'), order: 0, kind: 'file', width: 100, height: 50, roleRank: 0 },
]

describe('review canvas geometry', () => {
  it('places every node and routes the parent edge', () => {
    expect(nodes.length).toBe(2)
    const layout = computeReviewCanvasLayout(nodes)
    expect(layout.nodes).toHaveLength(nodes.length)
    expect(layout.edges).toHaveLength(1)
    expect(layout.nodes[1]?.y).toBeGreaterThan(layout.nodes[0]?.y ?? 0)
  })

  it('anchors tree connectors between card borders and reserves the full label width', () => {
    const explanation = 'Read after the source file and verify every changed hunk'
    const labeled = nodes.map((node) => node.id === reviewCanvasFileNodeId('child')
      ? { ...node, explanation } : node)
    expect(labeled.length).toBeGreaterThan(0)
    const layout = computeReviewCanvasLayout(labeled)
    const parent = layout.nodes.find((node) => node.id === reviewCanvasFileNodeId('parent'))
    const child = layout.nodes.find((node) => node.id === reviewCanvasFileNodeId('child'))
    const edge = layout.edges[0]
    if (parent === undefined || child === undefined || edge === undefined) throw new Error('Missing connector')
    expect(edge.path.startsWith(`M ${parent.x + parent.width / 2} ${parent.y + parent.height}`)).toBe(true)
    expect(edge.path.endsWith(`V ${child.y - REVIEW_CANVAS_ARROW_GAP_PX}`)).toBe(true)
    expect(edge.labelWidth).toBe(explanation.length * REVIEW_CANVAS_EDGE_LABEL_CHAR_WIDTH_PX
      + REVIEW_CANVAS_EDGE_LABEL_PADDING_PX * 2)
  })

  it('puts review step one at the top of Source order even when source ranks disagree', () => {
    const base = nodes[0]
    const child = nodes[1]
    if (base === undefined || child === undefined) throw new Error('Missing source cards')
    const source = [
      { ...base, id: 'last', sourceOrder: 0 },
      { ...child, id: 'first', parentId: null, sourceOrder: 2 },
      { ...child, id: 'middle', parentId: null, sourceOrder: 1 },
    ]
    expect(source.length).toBeGreaterThan(0)
    const ordered = computeReviewSourceLayout(source, ['first', 'middle', 'last'])
    expect(ordered.nodes.map((node) => node.id)).toEqual(['first', 'middle', 'last'])
    expect(ordered.nodes[0]?.y).toBeLessThan(ordered.nodes[1]?.y ?? 0)
  })
})
