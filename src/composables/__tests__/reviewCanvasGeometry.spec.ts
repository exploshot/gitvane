import { describe, expect, it } from 'vitest'
import { computeReviewCanvasLayout, reviewCanvasFileNodeId } from '@/composables/reviewCanvasGeometry'
import type { ReviewCanvasNodeInput } from '@/composables/reviewCanvasGeometry'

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
})
