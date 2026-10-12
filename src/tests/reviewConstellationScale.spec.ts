import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import GcCanvasMinimap from '@/components/molecules/GcCanvasMinimap.vue'
import { CANVAS_ARIA } from '@/constants/canvas'
import { buildReviewConstellation, computeReviewCanvasLayout } from '@/composables/useReviewConstellationLayout'
import { computeReviewDensity } from '@/composables/useReviewDensity'
import {
  REVIEW_CANVAS_CENTER_MOTION_MS,
  REVIEW_CANVAS_FOCUS_INSETS,
  REVIEW_CANVAS_MAX_RENDERED_NODES,
} from '@/constants/reviewCanvas'
import { REVIEW_RELATION_KIND_WEIGHTS } from '@/constants/reviewOrder'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnalysis, ReviewRelation } from '@/types/generated/bindings'

const FILE_COUNT = 1983
const STACK_COUNT = 256
const NODE_COUNT = 3145
const RELATION_COUNT = 23764
const VIEWPORT_WIDTH = 800
const VIEWPORT_HEIGHT = 600
const OID_LENGTH = 40
const PIXEL_PRECISION = 0

function scalePlan(): ReviewAnalysis {
  const files = Array.from({ length: FILE_COUNT }, (_, index) => {
    const id = `file-${index}`
    const sections = Array.from({ length: index < NODE_COUNT - FILE_COUNT ? 2 : 1 }, (_, section) => ({
      id: `section-${section}`, title: `${id} section ${section}`, reviewPriority: 'primary' as const,
      changeKind: 'runtime' as const, explanation: id, changedLineRanges: [],
    }))
    return {
      id, path: `src/${id}.ts`, previousPath: null, reviewPriority: 'primary' as const,
      changeKind: 'runtime' as const, explanation: id, lineCoverage: { kind: 'complete' as const },
      sectionTree: { sections, branches: sections.slice(1).map(section => ({
        parentId: sections[0]!.id, childId: section.id, order: 0, explanation: id,
      })) },
    }
  })
  const stacks = Array.from({ length: STACK_COUNT }, (_, index) => ({
    id: `stack-${index}`, title: `Stack ${index}`, explanation: 'Review stack',
    fileIds: files.filter((_, fileIndex) => fileIndex % STACK_COUNT === index).map(file => file.id),
  }))
  const relations: ReviewRelation[] = Array.from({ length: RELATION_COUNT }, (_, index) => ({
    fromNodeId: { kind: 'section', fileId: files[index % FILE_COUNT]!.id, sectionId: 'section-0' },
    toNodeId: { kind: 'section', fileId: files[(index + 1 + Math.floor(index / FILE_COUNT)) % FILE_COUNT]!.id, sectionId: 'section-0' },
    kind: 'siblingPath', weight: REVIEW_RELATION_KIND_WEIGHTS.siblingPath,
    evidence: { kind: 'sharedSymbol', symbol: `symbol-${index}` },
  }))
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
      pullRequestId: '14', baseOid: '1'.repeat(OID_LENGTH), headOid: '2'.repeat(OID_LENGTH) },
    intent: 'Review', summary: 'Large review', confidence: null, files, stacks, relations,
    fileTree: stacks.map(stack => ({ stackId: stack.id, tree: {
      branches: stack.fileIds.slice(1).map((id, order) => ({
        parentId: stack.fileIds[0]!, childId: id, order, explanation: stack.title,
      })),
    } })),
  })
}

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

describe('NGG-943 constellation at PR scale', () => {
  it.each([false, true])('centers the active route after delayed measurement (reduced motion: %s)', async (reducedMotion) => {
    const plan = scalePlan()
    expect(plan.files).toHaveLength(FILE_COUNT)
    expect(plan.stacks).toHaveLength(STACK_COUNT)
    expect(plan.relations).toHaveLength(RELATION_COUNT)
    const density = computeReviewDensity(plan, '10x')
    expect(density.visibleCount).toBe(NODE_COUNT)
    expect(density.foldedCount).toBe(0)
    const constellation = buildReviewConstellation(plan, density.visibleFiles, density.visibleSections, density.foldGroups, null)
    const layout = computeReviewCanvasLayout(constellation.nodes, constellation.relations)
    expect(layout.nodes).toHaveLength(NODE_COUNT)
    expect(layout.width).toBeGreaterThan(VIEWPORT_WIDTH)
    expect(layout.height).toBeGreaterThan(0)
    const roots = layout.nodes.filter(node => node.parentId === null)
    expect(roots).toHaveLength(STACK_COUNT)
    for (const node of layout.nodes) {
      expect(Number.isFinite(node.x) && Number.isFinite(node.y)).toBe(true)
    }
    const rootTop = Math.min(...layout.nodes.map(node => node.y))
    for (const root of roots) expect(root.y).toBe(rootTop)

    const observers = new Map<Element, ResizeObserverCallback>()
    vi.stubGlobal('ResizeObserver', class {
      constructor(private readonly callback: ResizeObserverCallback) {}
      observe(target: Element): void { observers.set(target, this.callback) }
      disconnect(): void {}
      unobserve(): void {}
    })
    vi.stubGlobal('matchMedia', (query: string) => ({ matches: reducedMotion, media: query }))
    const frames = new Map<number, FrameRequestCallback>()
    let frameId = 0
    let time = 0
    vi.spyOn(performance, 'now').mockImplementation(() => time)
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
      frames.set(++frameId, callback)
      return frameId
    })
    vi.stubGlobal('cancelAnimationFrame', (id: number) => frames.delete(id))
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: plan, density: '10x' },
      global: { plugins: [createPinia()], stubs: { GcReviewStackRail: true } },
    })
    await nextTick()
    await wrapper.get(`[aria-label="${CANVAS_ARIA.minimapToggle}"]`).trigger('click')
    const canvas = wrapper.get('.review-canvas').element
    const measure = observers.get(canvas)
    expect(measure).toBeDefined()
    measure!([{ target: canvas, contentRect: { width: VIEWPORT_WIDTH, height: VIEWPORT_HEIGHT } } as ResizeObserverEntry], {} as ResizeObserver)
    await nextTick()
    const firstStep = constellation.steps[0]
    if (firstStep === undefined) throw new Error('Missing first review step')
    const firstCard = constellation.cards.get(firstStep)
    if (firstCard === undefined || firstCard.kind !== 'section') throw new Error('Missing first section')
    const controller = wrapper.vm as unknown as { selectNode(node: { kind: 'section'; fileId: string; sectionId: string }): void }
    controller.selectNode({ kind: 'section', fileId: firstCard.fileId, sectionId: firstCard.section.id })
    await nextTick()
    time += REVIEW_CANVAS_CENTER_MOTION_MS
    const pending = [...frames.values()]
    frames.clear()
    for (const frame of pending) frame(time)
    await nextTick()

    const visible = wrapper.getComponent(GcCanvasMinimap).props('visibleRect')
    expect(visible.width).toBe(VIEWPORT_WIDTH)
    expect(visible.height).toBe(VIEWPORT_HEIGHT)
    const rendered = wrapper.findAll('[data-review-canvas-node]')
    expect(rendered.length).toBeGreaterThan(0)
    expect(rendered.length).toBeLessThanOrEqual(REVIEW_CANVAS_MAX_RENDERED_NODES)
    const active = wrapper.get(`[data-review-canvas-node="${firstStep}"]`).element as HTMLElement
    const left = Number.parseFloat(active.style.left)
    const top = Number.parseFloat(active.style.top)
    const width = Number.parseFloat(active.style.width)
    const height = Number.parseFloat(active.style.height)
    const expectedLeft = left + width / 2 - (VIEWPORT_WIDTH + REVIEW_CANVAS_FOCUS_INSETS.left - REVIEW_CANVAS_FOCUS_INSETS.right) / 2
    const expectedTop = top + height / 2 - (VIEWPORT_HEIGHT + REVIEW_CANVAS_FOCUS_INSETS.top - REVIEW_CANVAS_FOCUS_INSETS.bottom) / 2
    expect(visible.left).toBeCloseTo(expectedLeft, PIXEL_PRECISION)
    expect(visible.top).toBeCloseTo(expectedTop, PIXEL_PRECISION)
    expect(left).toBeGreaterThanOrEqual(visible.left)
    expect(left + width).toBeLessThanOrEqual(visible.left + visible.width)
    expect(top).toBeGreaterThanOrEqual(visible.top)
    expect(top + height).toBeLessThanOrEqual(visible.top + visible.height)
  })
})
