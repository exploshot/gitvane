import { describe, expect, it } from 'vitest'

import {
  reviewGroupLabels,
  reviewNodeRect,
  reviewNodeStyle,
  reviewOverviewPaths,
  reviewRelationEdgeStyle,
  visibleReviewEdges,
  visibleReviewNodes,
  visibleReviewRelationEdges,
} from '@/composables/reviewConstellationGeometry'
import type { ReviewCanvasLayout, ReviewCanvasNode } from '@/composables/useReviewConstellationLayout'
import { REVIEW_CANVAS_MAX_RENDERED_EDGES, REVIEW_CANVAS_MAX_RENDERED_NODES } from '@/constants/reviewCanvas'
import { reviewFile } from '@/tests/support/reviewAnalysisFixtures'

const VISIBLE_RECT = { left: 0, top: 0, width: 400, height: 300 }
const OFFSCREEN_X = 2000
const NODE_COUNT = REVIEW_CANVAS_MAX_RENDERED_NODES + 2
const EDGE_COUNT = REVIEW_CANVAS_MAX_RENDERED_EDGES + 1

function node(id: string, x: number, y: number): ReviewCanvasNode {
  return { id, parentId: null, order: 0, kind: 'section', width: 40, height: 20,
    roleRank: 0, depth: 0, x, y, stackId: 'stack' }
}

function layout(nodes: readonly ReviewCanvasNode[]): ReviewCanvasLayout {
  return { nodes, edges: [], relationEdges: [], width: 2500, height: 300 }
}

describe('review constellation geometry', () => {
  it('keeps the selected node within the bounded visible population', () => {
    const nodes = Array.from({ length: NODE_COUNT }, (_, index) => node(`node-${index}`, 10, 10))
    expect(nodes.length).toBeGreaterThan(REVIEW_CANVAS_MAX_RENDERED_NODES)
    const selectedId = nodes.at(-1)?.id
    if (selectedId === undefined) throw new Error('Missing selected node')
    const visible = visibleReviewNodes(nodes, VISIBLE_RECT, selectedId, true)
    expect(visible).toHaveLength(REVIEW_CANVAS_MAX_RENDERED_NODES)
    expect(visible.some((entry) => entry.id === selectedId)).toBe(true)
    expect(visibleReviewNodes(nodes, { ...VISIBLE_RECT, width: 0 }, selectedId, true)).toEqual([])
  })

  it('culls distant nodes and connector bounds while preserving a visible relation', () => {
    const near = node('near', 10, 10)
    const child = node('child', 120, 60)
    const far = node('far', OFFSCREEN_X, 10)
    const farChild = node('far-child', OFFSCREEN_X + 80, 60)
    const scene: ReviewCanvasLayout = {
      ...layout([near, child, far, farChild]),
      edges: [
        { id: 'near-child', parentId: 'near', childId: 'child', path: '', straightPath: '', explanation: null, labelX: 80, labelY: 50, labelWidth: 0 },
        { id: 'near-far', parentId: 'near', childId: 'far', path: '', straightPath: '', explanation: null, labelX: 800, labelY: 50, labelWidth: 0 },
        { id: 'far-child', parentId: 'far', childId: 'far-child', path: '', straightPath: '', explanation: null, labelX: OFFSCREEN_X, labelY: 50, labelWidth: 0 },
      ],
      relationEdges: [
        { id: 'relation', fromId: 'near', toId: 'child', kind: 'moduleImport', path: '' },
        { id: 'offscreen-relation', fromId: 'near', toId: 'far', kind: 'moduleImport', path: '' },
      ],
    }
    expect(scene.nodes.length).toBe(4)
    expect(visibleReviewNodes(scene.nodes, VISIBLE_RECT, null, true).map((entry) => entry.id)).toEqual(['near', 'child'])
    expect(visibleReviewEdges(scene, VISIBLE_RECT).map((edge) => edge.id)).toEqual(['near-child'])
    expect(scene.relationEdges.length).toBeGreaterThan(0)
    expect(visibleReviewRelationEdges(scene, VISIBLE_RECT, 'near', new Set(['relation', 'offscreen-relation'])).map((edge) => edge.id)).toEqual(['relation'])
    expect(visibleReviewRelationEdges(scene, VISIBLE_RECT, null, new Set(['relation']))).toEqual([])
  })

  it('omits connectors whose endpoint cards are clipped by the viewport', () => {
    const parent = node('parent', 10, 10)
    const clipped = node('clipped', VISIBLE_RECT.width - 20, 60)
    const edge = { id: 'parent-clipped', parentId: parent.id, childId: clipped.id,
      path: 'M 30 30 V 50 H 400 V 60', straightPath: '', explanation: null,
      labelX: 400, labelY: 50, labelWidth: 0 }
    const scene: ReviewCanvasLayout = { ...layout([parent, clipped]), edges: [edge],
      relationEdges: [{ id: 'relation', fromId: parent.id, toId: clipped.id, kind: 'moduleImport', path: edge.path }] }
    expect(scene.edges.length).toBeGreaterThan(0)
    expect(scene.relationEdges.length).toBeGreaterThan(0)
    expect(visibleReviewEdges(scene, VISIBLE_RECT)).toEqual([])
    expect(visibleReviewRelationEdges(scene, VISIBLE_RECT, parent.id, new Set(['relation']))).toEqual([])
  })

  it('caps eligible visible tree connectors in geometry', () => {
    const parent = node('parent', 10, 10)
    const children = Array.from({ length: EDGE_COUNT }, (_, index) => node(`child-${index}`, 120, 60))
    const scene: ReviewCanvasLayout = {
      ...layout([parent, ...children]),
      edges: children.map((child) => ({
        id: `parent-${child.id}`, parentId: parent.id, childId: child.id,
        path: '', straightPath: '', explanation: null, labelX: 80, labelY: 50, labelWidth: 0,
      })),
    }
    expect(scene.edges.length).toBe(EDGE_COUNT)
    expect(scene.nodes.every((entry) => entry.x >= VISIBLE_RECT.left && entry.y >= VISIBLE_RECT.top
      && entry.x + entry.width <= VISIBLE_RECT.left + VISIBLE_RECT.width
      && entry.y + entry.height <= VISIBLE_RECT.top + VISIBLE_RECT.height)).toBe(true)
    const visible = visibleReviewEdges(scene, VISIBLE_RECT)
    expect(visible).toHaveLength(REVIEW_CANVAS_MAX_RENDERED_EDGES)
    expect(visible[0]?.id).toBe(scene.edges[0]?.id)
    expect(visible.at(-1)?.id).toBe(scene.edges[REVIEW_CANVAS_MAX_RENDERED_EDGES - 1]?.id)
  })

  it('derives labels, overview paths, and node geometry from placed nodes', () => {
    const placed = node('section', 10, 20)
    const scene = layout([placed])
    const file = reviewFile({ id: 'file', path: 'src/file.ts', previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: null })
    const cards = new Map([['section', { kind: 'file' as const, id: 'section', file }]])
    expect(scene.nodes.length).toBe(1)
    expect(reviewNodeRect(placed)).toEqual({ left: 10, top: 20, width: 40, height: 20 })
    expect(reviewNodeStyle(placed)).toEqual({ left: '10px', top: '20px', width: '40px', height: '20px' })
    const labels = reviewGroupLabels(scene, cards, new Map([['file', file.path]]))
    expect(labels.length).toBeGreaterThan(0)
    expect(labels[0]?.title).toBe(file.path)
    expect(reviewOverviewPaths(scene.nodes, new Map([['section', 'primary']]))[0]?.path).toContain('M 10 20')
    expect(reviewRelationEdgeStyle({ id: 'relation', fromId: 'section', toId: 'other', kind: 'moduleImport', path: '' })).toHaveProperty('strokeDasharray')
  })
})
