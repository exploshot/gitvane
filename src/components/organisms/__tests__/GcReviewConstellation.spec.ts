import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { config, enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { parse } from 'postcss'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import GcImageComparison from '@/components/molecules/GcImageComparison.vue'
import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import { CANVAS_ARIA } from '@/constants/canvas'
import { diffFile, mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { expansionNodeKey, useReviewDensity } from '@/composables/useReviewDensity'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_CANVAS_ARIA,
  REVIEW_CANVAS_NODE_COPY,
  REVIEW_CONSTELLATION_COPY,
  REVIEW_DENSITY_COPY,
  REVIEW_NODE_EXPANSION_BATCH_LIMIT,
} from '@/constants/reviewAnalysis'
import {
  REVIEW_CANVAS_FIT_PADDING_PX,
  REVIEW_CANVAS_FOCUS_INSETS,
  REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX,
  REVIEW_CANVAS_MAX_RELATION_EDGES,
  REVIEW_CANVAS_MAX_RENDERED_RELATION_EDGES,
  REVIEW_CANVAS_MAX_RENDERED_EDGES,
  REVIEW_CANVAS_MAX_RENDERED_NODES,
  REVIEW_CANVAS_MIN_READABLE_ZOOM,
  REVIEW_CANVAS_MINIMAP,
  REVIEW_CANVAS_RELATION_EDGE_OPACITY_VAR,
  REVIEW_CANVAS_WINDOW_THRESHOLD,
  REVIEW_CANVAS_TILE_FONT_PX,
  REVIEW_CANVAS_ZOOM_STEP,
  reviewRelationKindOpacity,
} from '@/constants/reviewCanvas'
import { REVIEW_CONSTELLATION_DESIGN_COPY } from '@/constants/reviewConstellation'
import { REVIEW_RELATION_KIND_WEIGHTS } from '@/constants/reviewOrder'
import { REVIEW_SCOPED_DIFF_COPY } from '@/constants/reviewDiff'
import { pointerEvent } from '@/tests/support/pointerEvents'
import { reviewAnalysis, reviewFile, reviewStack } from '@/tests/support/reviewAnalysisFixtures'
import type { DiffFile, DiffHunk, ReviewAnalysis, ReviewAnchor, ReviewDensity, ReviewFile, ReviewNodeId, ReviewRelation, SetReviewNodesExpandedRequest } from '@/types/generated/bindings'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)

const VIEWPORT_WIDTH_PX = 800
const VIEWPORT_HEIGHT_PX = 600
const POINTER_ID = 7
const DRAG_ORIGIN_X = 100
const DRAG_ORIGIN_Y = 100
const DRAG_DISTANCE_X = 60
const DRAG_DISTANCE_Y = 40
const TREMBLE_PX = 2
const WHEEL_DELTA_PX = 100
const DIFF_SCROLL_HEIGHT_PX = 1000
const DIFF_CLIENT_HEIGHT_PX = 200
const LARGE_FILE_COUNT = 72
const FIRST_STACK_CARD_COUNT = 224
const PERCENT = 100
const FOCUS_TOLERANCE_PX = 1
const NARROW_VIEWPORT_MEDIA = '(max-width: 900px)'

function constellationStyles() {
  const source = readFileSync(resolve('src/components/organisms/GcReviewConstellation.vue'), 'utf8')
  const css = /<style scoped>([\s\S]*?)<\/style>/.exec(source)?.[1]
  if (css === undefined) throw new Error('Missing constellation scoped styles')
  return parse(css)
}

function constellationDeclarations(
  selector: string,
  media?: string,
  styles = constellationStyles(),
): Record<string, string> {
  const declarations: Record<string, string> = {}
  styles.walkRules((rule) => {
    if (!rule.selector.split(',').some(part => part.trim() === selector)) return
    const parent = rule.parent
    const matchesScope = media === undefined
      ? parent === styles
      : parent?.type === 'atrule' && parent.name === 'media'
        && parent.params === media && parent.parent === styles
    if (!matchesScope) return
    rule.each((node) => {
      if (node.type === 'decl') declarations[node.prop] = node.value
    })
  })
  if (Object.keys(declarations).length === 0) throw new Error(`Missing CSS rule: ${selector}`)
  return declarations
}

function resizeEntry(target: Element): ResizeObserverEntry {
  return {
    target,
    contentRect: {
      width: VIEWPORT_WIDTH_PX,
      height: VIEWPORT_HEIGHT_PX,
      top: 0,
      left: 0,
      right: VIEWPORT_WIDTH_PX,
      bottom: VIEWPORT_HEIGHT_PX,
      x: 0,
      y: 0,
    },
  } as unknown as ResizeObserverEntry
}

class ResizeObserverStub {
  constructor(private readonly callback: ResizeObserverCallback) {}
  observe(target: Element): void {
    this.callback([resizeEntry(target)], this as unknown as ResizeObserver)
  }
  unobserve(): void {}
  disconnect(): void {}
}

class DelayedResizeObserverStub {
  private static current: DelayedResizeObserverStub | null = null
  constructor(private readonly callback: ResizeObserverCallback) { DelayedResizeObserverStub.current = this }
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
  static flush(): void {
    DelayedResizeObserverStub.current?.callback([resizeEntry(document.createElement('section'))], DelayedResizeObserverStub.current as unknown as ResizeObserver)
  }
}

const REDUCED_MOTION_TOKEN = 'reduce'

function reducedMotionQuery(query: string): MediaQueryList {
  return {
    matches: query.includes(REDUCED_MOTION_TOKEN),
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  } as unknown as MediaQueryList
}

enableAutoUnmount(afterEach)

beforeEach(() => {
  const pinia = createPinia()
  setActivePinia(pinia)
  config.global.plugins = [pinia]
  vi.stubGlobal('ResizeObserver', ResizeObserverStub)
  vi.stubGlobal('matchMedia', reducedMotionQuery)
})

afterEach(() => {
  config.global.plugins = []
  vi.unstubAllGlobals()
})

function range(filePath: string, lineStart: number, lineEnd: number) {
  return { filePath, side: 'new' as const, lineStart, lineEnd, baseOid, headOid, contextHash: digest, targetHash: digest }
}

function analysis(): ReviewAnalysis {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pull-request-1', baseOid, headOid },
    intent: 'Confirm the request path before its documentation.',
    summary: 'Read the runtime change, then the guide, then the generated bundle.',
    confidence: 0.8,
    stacks: [{ id: 'request-path', title: 'Request path', explanation: 'Runtime first.', fileIds: ['runtime', 'docs', 'bundle'] }],
    files: [
      {
        id: 'runtime',
        path: 'src/request.ts',
        previousPath: null,
        reviewPriority: 'primary',
        changeKind: 'runtime',
        explanation: 'The request flow changes here.',
        lineCoverage: { kind: 'complete' },
        sectionTree: {
          sections: [
            { id: 'handler', title: 'Request handler', reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Check the changed validation branch.', changedLineRanges: [range('src/request.ts', 14, 16), range('src/request.ts', 30, 32)] },
            { id: 'validation', title: 'Validation', reviewPriority: 'secondary', changeKind: 'runtime', explanation: 'Check the validation outcome.', changedLineRanges: [range('src/request.ts', 21, 21)] },
          ],
          branches: [{ parentId: 'handler', childId: 'validation', order: 0, explanation: 'Review validation after the request handler.' }],
        },
      },
      {
        id: 'docs',
        path: 'docs/request.md',
        previousPath: null,
        reviewPriority: 'secondary',
        changeKind: 'docs',
        explanation: 'The guide follows the runtime change.',
        lineCoverage: { kind: 'complete' },
        sectionTree: {
          sections: [{ id: 'guide', title: 'Guide', reviewPriority: 'secondary', changeKind: 'docs', explanation: 'Confirm the guide matches the new behavior.', changedLineRanges: [range('docs/request.md', 3, 8)] }],
          branches: [],
        },
      },
      {
        id: 'bundle',
        path: 'dist/request.js',
        previousPath: null,
        reviewPriority: 'skim',
        changeKind: 'generated',
        explanation: 'The bundle is regenerated.',
        lineCoverage: { kind: 'complete' },
        sectionTree: { sections: [{ id: 'output', title: 'Output', reviewPriority: 'skim', changeKind: 'generated', explanation: 'Regenerated output.', changedLineRanges: [range('dist/request.js', 1, 40)] }], branches: [] },
      },
    ],
    fileTree: [{ stackId: 'request-path', tree: { branches: [] } }],
  })
}

const RELATION_EDGE_TEST_KIND = 'siblingPath'

function analysisWithRelation(): ReviewAnalysis {
  const plan = analysis()
  const relations: ReviewRelation[] = [{
    fromNodeId: { kind: 'file', fileId: 'runtime' },
    toNodeId: { kind: 'file', fileId: 'docs' },
    kind: RELATION_EDGE_TEST_KIND,
    weight: REVIEW_RELATION_KIND_WEIGHTS[RELATION_EDGE_TEST_KIND],
    evidence: { kind: 'sharedSymbol', symbol: 'shared' },
  }]
  return { ...plan, relations }
}

function largeFile(index: number): ReviewFile {
  const path = `src/module-${index}.ts`
  return reviewFile({
    id: `file-${index}`,
    path,
    previousPath: null,
    reviewPriority: 'primary',
    changeKind: 'runtime',
    explanation: `Module ${index} changed.`,
    lineCoverage: { kind: 'complete' },
    sectionTree: {
      sections: [{ id: `section-${index}`, title: `Section ${index}`, reviewPriority: 'primary', changeKind: 'runtime', explanation: `Inspect module ${index}.`, changedLineRanges: [range(path, 1, 4)] }],
      branches: [],
    },
  })
}

function droppedRelationAnalysis(): ReviewAnalysis {
  const plan = analysis()
  const relations: ReviewRelation[] = [{
    fromNodeId: { kind: 'file', fileId: 'runtime' },
    toNodeId: { kind: 'file', fileId: 'missing' },
    kind: RELATION_EDGE_TEST_KIND,
    weight: REVIEW_RELATION_KIND_WEIGHTS[RELATION_EDGE_TEST_KIND],
    evidence: { kind: 'sharedSymbol', symbol: 'shared' },
  }]
  return { ...plan, relations }
}

function overflowRelationAnalysis(): ReviewAnalysis {
  const plan = largeAnalysis()
  const files = plan.files
  const relations: ReviewRelation[] = []
  const requested = REVIEW_CANVAS_MAX_RELATION_EDGES + 1
  for (let from = 0; from < files.length && relations.length < requested; from += 1) {
    for (let to = from + 1; to < files.length && relations.length < requested; to += 1) {
      const fromFile = files[from]
      const toFile = files[to]
      if (fromFile === undefined || toFile === undefined) continue
      relations.push({
        fromNodeId: { kind: 'file', fileId: fromFile.id },
        toNodeId: { kind: 'file', fileId: toFile.id },
        kind: RELATION_EDGE_TEST_KIND,
        weight: REVIEW_RELATION_KIND_WEIGHTS[RELATION_EDGE_TEST_KIND],
        evidence: { kind: 'sharedSymbol', symbol: `symbol-${from}-${to}` },
      })
    }
  }
  return { ...plan, relations }
}

function focusedOverflowRelationAnalysis(): ReviewAnalysis {
  const plan = largeAnalysis()
  const files = plan.files.map((file, index) => ({ ...file, ranking: { ...file.ranking, orderRank: index } }))
  const focusFile = files[0]
  if (focusFile === undefined) throw new Error('Missing focused relation file')
  const relations: ReviewRelation[] = files.slice(1).map((file) => ({
    fromNodeId: { kind: 'file', fileId: focusFile.id },
    toNodeId: { kind: 'file', fileId: file.id },
    kind: RELATION_EDGE_TEST_KIND,
    weight: REVIEW_RELATION_KIND_WEIGHTS[RELATION_EDGE_TEST_KIND],
    evidence: { kind: 'sharedSymbol', symbol: file.id },
  }))
  return { ...plan, files, relations }
}

function largeAnalysis(): ReviewAnalysis {
  const files = Array.from({ length: LARGE_FILE_COUNT }, (_, index) => largeFile(index))
  return {
    ...analysis(),
    stacks: [reviewStack({ id: 'everything', title: 'Everything', explanation: 'All modules.', fileIds: files.map((file) => file.id) })],
    files,
    fileTree: [{ stackId: 'everything', tree: { branches: [] } }],
  }
}

function diffOf(path: string): DiffFile {
  return { ...diffFile, oldPath: path, newPath: path, hunks: [mixedHunk] }
}

function diffWithLineCount(path: string, count: number): DiffFile {
  const template = mixedHunk.lines[0]!
  const lines = Array.from({ length: count }, (_, index) => ({
    ...template,
    oldLineno: index + 1,
    newLineno: index + 1,
    content: `line ${index + 1}\n`,
  }))
  return { ...diffOf(path), hunks: [{ ...mixedHunk, lines }] }
}

const GUIDE_HUNK_MARKER = 'guide-scoped'
const UNRELATED_HUNK_MARKER = 'guide-unrelated'
const GUIDE_HUNK_START = 7
const UNRELATED_HUNK_START = 40
const SCOPED_HUNK_LINES = 2

function markedHunk(newStart: number, marker: string): DiffHunk {
  return {
    selection: null,
    header: `@@ -${newStart},${SCOPED_HUNK_LINES} +${newStart},${SCOPED_HUNK_LINES} @@`,
    oldStart: newStart,
    oldLines: SCOPED_HUNK_LINES,
    newStart,
    newLines: SCOPED_HUNK_LINES,
    lines: [
      { origin: 'context', oldLineno: newStart, newLineno: newStart, content: `${marker} context\n`, rawContent: [] },
      { origin: 'addition', oldLineno: null, newLineno: newStart + 1, content: `${marker} added\n`, rawContent: [] },
    ],
  }
}

function diffWithScopedHunks(path: string): DiffFile {
  return {
    ...diffOf(path),
    hunks: [markedHunk(GUIDE_HUNK_START, GUIDE_HUNK_MARKER), markedHunk(UNRELATED_HUNK_START, UNRELATED_HUNK_MARKER)],
  }
}

function canvas(density: ReviewDensity = '10x', expandedNodes: readonly ReviewNodeId[] = []) {
  const plan = analysis()
  const expandedNodeKeysByStackId = new Map<string, Set<string>>()
  for (const node of expandedNodes) {
    const stackId = plan.stacks.find(stack => stack.fileIds.includes(node.fileId))?.id
    if (stackId === undefined) throw new Error(`no stack for ${node.fileId}`)
    const keys = expandedNodeKeysByStackId.get(stackId) ?? new Set<string>()
    keys.add(expansionNodeKey(node))
    expandedNodeKeysByStackId.set(stackId, keys)
  }
  const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density, expandedNodeKeysByStackId } })
  api(wrapper).selectNode({ kind: 'section', fileId: 'runtime', sectionId: 'handler' })
  return wrapper
}

type Canvas = ReturnType<typeof canvas>

interface ConstellationApi {
  selectNode(node: ReviewNodeId): void
  nextStep(): void
  nextFile(): void
  previousFile(): void
  zoomIn(): void
  zoomOut(): void
  zoomToFit(): void
}

function api(wrapper: Canvas): ConstellationApi {
  return wrapper.vm as unknown as ConstellationApi
}

function visible(density: ReviewDensity, plan: ReviewAnalysis = analysis()) {
  const view = useReviewDensity(() => plan, () => density, () => new Map())
  const sections = [...view.visibleSections.value.values()].flat()
  return { files: view.visibleFiles.value, sections, foldGroups: view.foldGroups.value }
}

const sectionOf = (id: string) => analysis().files.flatMap((file) => file.sectionTree?.sections ?? []).find((section) => section.id === id)

function canvasElement(wrapper: Canvas): HTMLElement {
  return wrapper.get('.review-canvas').element as HTMLElement
}

function stageZoom(wrapper: Canvas): number {
  const transform = (wrapper.get('.review-canvas-stage').element as HTMLElement).style.transform
  const matched = /scale\(([\d.]+)\)/.exec(transform)
  if (matched === null) throw new Error(`Missing stage scale in ${transform}`)
  return Number(matched[1])
}

function stageTransform(wrapper: Canvas): string {
  return (wrapper.get('.review-canvas-stage').element as HTMLElement).style.transform
}

function stageTranslate(wrapper: Canvas): { x: number; y: number } {
  const matched = /translate\((-?[\d.]+)px, (-?[\d.]+)px\)/.exec(stageTransform(wrapper))
  if (matched === null) throw new Error(`NGG-486: the stage carries no translate in ${stageTransform(wrapper)}`)
  return { x: Number(matched[1]), y: Number(matched[2]) }
}

function clampedPointerOffset(anchored: number, extent: number, viewport: number): number {
  if (extent <= viewport) return (viewport - extent) / 2
  return Math.min(0, Math.max(viewport - extent, anchored))
}

function expectPlacedNodesFit(wrapper: Canvas): void {
  const nodes = wrapper.findAll('[data-review-canvas-node]')
  expect(nodes.length).toBeGreaterThan(0)
  const zoom = stageZoom(wrapper)
  const pan = stageTranslate(wrapper)
  for (const entry of nodes) {
    const node = entry.element as HTMLElement
    const left = pan.x + Number.parseFloat(node.style.left) * zoom
    const top = pan.y + Number.parseFloat(node.style.top) * zoom
    const right = left + Number.parseFloat(node.style.width) * zoom
    const bottom = top + Number.parseFloat(node.style.height) * zoom
    expect(left).toBeGreaterThanOrEqual(REVIEW_CANVAS_FIT_PADDING_PX / 2)
    expect(top).toBeGreaterThanOrEqual(REVIEW_CANVAS_FIT_PADDING_PX / 2)
    expect(right).toBeLessThanOrEqual(VIEWPORT_WIDTH_PX - REVIEW_CANVAS_FIT_PADDING_PX / 2)
    expect(bottom).toBeLessThanOrEqual(VIEWPORT_HEIGHT_PX - REVIEW_CANVAS_FIT_PADDING_PX / 2)
  }
}

function expectFocusedCardVisible(wrapper: Canvas): void {
  const selected = wrapper.findAll('[data-review-canvas-node][aria-selected="true"]')
  expect(selected.length).toBe(1)
  const node = selected[0]?.element as HTMLElement
  const pan = stageTranslate(wrapper)
  const zoom = stageZoom(wrapper)
  const left = pan.x + Number.parseFloat(node.style.left) * zoom
  const top = pan.y + Number.parseFloat(node.style.top) * zoom
  const right = left + Number.parseFloat(node.style.width) * zoom
  const bottom = top + Number.parseFloat(node.style.height) * zoom
  expect(left).toBeGreaterThanOrEqual(REVIEW_CANVAS_FOCUS_INSETS.left - FOCUS_TOLERANCE_PX)
  expect(top).toBeGreaterThanOrEqual(REVIEW_CANVAS_FOCUS_INSETS.top - FOCUS_TOLERANCE_PX)
  expect(right).toBeLessThanOrEqual(VIEWPORT_WIDTH_PX - REVIEW_CANVAS_FOCUS_INSETS.right + FOCUS_TOLERANCE_PX)
  expect(bottom).toBeLessThanOrEqual(VIEWPORT_HEIGHT_PX - REVIEW_CANVAS_FOCUS_INSETS.bottom + FOCUS_TOLERANCE_PX)
}

function wheelEvent(deltaY: number, ctrlKey: boolean): WheelEvent {
  return new WheelEvent('wheel', {
    bubbles: true,
    cancelable: true,
    deltaY,
    ctrlKey,
    clientX: VIEWPORT_WIDTH_PX / 2,
    clientY: VIEWPORT_HEIGHT_PX / 2,
  })
}

function announcement(wrapper: Canvas): string {
  return wrapper.get('.review-constellation-announcement').text()
}

function card(wrapper: Canvas, sectionId: string) {
  return wrapper.get(`[data-review-canvas-card="${sectionId}"]`)
}

function lastAnchor(wrapper: Canvas) {
  const emitted = wrapper.emitted<[ReviewAnchor]>('selectAnchor') ?? []
  return emitted[emitted.length - 1]?.[0]
}

describe('GcReviewConstellation', () => {
  it.each([null, '/linked'])('uses managed Review blobs and scrolls image previews with repo path %s', async repoPath => {
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const plan = analysis()
    expect(plan.files.length).toBeGreaterThan(0)
    const binaryReview: ReviewFile = { ...plan.files[0]!, path: 'assets/image.png',
      lineCoverage: { kind: 'noTextualChanges', reason: 'binary' }, sectionTree: null }
    const imagePlan = { ...plan, files: plan.files.map(file => file.id === 'runtime' ? binaryReview : file) }
    const imageFile: DiffFile = { ...diffOf('assets/image.png'), binary: true, hunks: [],
      oldBlob: { oid: baseOid, bytes: 8 }, newBlob: { oid: headOid, bytes: 12 } }
    const fileDiffs = { runtime: { diff: imageFile, loading: false, error: null } }
    expect(Object.keys(fileDiffs).length).toBeGreaterThan(0)
    expect(binaryReview.sectionTree).toBeNull()
    const wrapper = mount(GcReviewConstellation, { props: { analysis: imagePlan, density: '10x',
      repoPath, review, baseOid, headOid } })
    const fileCards = wrapper.findAll('[data-review-canvas-file="runtime"]')
    expect(fileCards).toHaveLength(1)
    const requests = wrapper.emitted<[readonly string[]]>('requestFileDiffs') ?? []
    expect(requests.length).toBeGreaterThan(0)
    expect(requests.some(([ids]) => ids.includes('runtime'))).toBe(true)
    await wrapper.setProps({ fileDiffs })
    await wrapper.get('[data-review-canvas-file="runtime"]').trigger('click')
    await nextTick()
    const preview = wrapper.findAllComponents(GcImageComparison)
    expect(preview).toHaveLength(1)
    expect(preview[0]?.props('source')).toEqual({ kind: 'review', review, baseOid, headOid })
    expect(wrapper.findAll('[data-image-comparison]')).toHaveLength(1)
    const imagePanel = wrapper.get('.review-constellation-file-preview').element as HTMLElement
    Object.defineProperty(imagePanel, 'scrollHeight', { value: DIFF_SCROLL_HEIGHT_PX, configurable: true })
    Object.defineProperty(imagePanel, 'clientHeight', { value: DIFF_CLIENT_HEIGHT_PX, configurable: true })
    const resting = stageTransform(wrapper)
    const scrolling = wheelEvent(WHEEL_DELTA_PX, false)
    imagePanel.dispatchEvent(scrolling)
    expect(scrolling.defaultPrevented).toBe(false)
    expect(stageTransform(wrapper)).toBe(resting)
    imagePanel.scrollTop = DIFF_SCROLL_HEIGHT_PX - DIFF_CLIENT_HEIGHT_PX
    const atEnd = wheelEvent(WHEEL_DELTA_PX, false)
    imagePanel.dispatchEvent(atEnd)
    expect(atEnd.defaultPrevented).toBe(true)
    expect(stageTransform(wrapper)).toBe(resting)
  })
  it('states the empty and busy canvases without a skeleton', () => {
    const empty = mount(GcReviewConstellation, { props: { analysis: null, density: '1x' } })
    expect(empty.get('.review-constellation-empty').text()).toContain(REVIEW_ANALYSIS_COPY.noPlanBody)
    expect(empty.find('.review-canvas-stage').exists()).toBe(false)
    const busy = mount(GcReviewConstellation, { props: { analysis: null, density: '1x', analyzing: true } })
    expect(busy.find('[data-ui="review-constellation.skeleton"]').exists()).toBe(false)
    expect(busy.get('.review-constellation-empty button').attributes('disabled')).toBeDefined()
  })

  it('draws section trees with the entry above its children and labelled arrows', async () => {
    const expected = visible('10x')
    expect(expected.sections).toHaveLength(4)
    const wrapper = canvas()
    await nextTick()
    expect(wrapper.findAll('[data-review-canvas-card]')).toHaveLength(4)
    expect(wrapper.findAll('[data-review-canvas-file]')).toHaveLength(0)
    expect(wrapper.findAll('[data-review-canvas-node]')).toHaveLength(4)
    const edges = wrapper.findAll('.review-constellation-edge')
    expect(edges).toHaveLength(1)
    expect(edges[0]?.attributes('marker-end')).toBe('url(#review-constellation-arrow)')
    const root = wrapper.get('[data-review-canvas-node="section:runtime:handler"]').element as HTMLElement
    const child = wrapper.get('[data-review-canvas-node="section:runtime:validation"]').element as HTMLElement
    expect(parseFloat(root.style.top)).toBeLessThan(parseFloat(child.style.top))
    expect(wrapper.text()).toContain('Review validation after the request handler.')
  })

  it('offers tree and Source-order as canvas layouts', async () => {
    const wrapper = canvas()
    const treeNodes = wrapper.findAll('[data-review-canvas-node]')
    expect(treeNodes.length).toBeGreaterThan(0)
    expect(wrapper.findAll('.review-stack-label')).toHaveLength(0)
    const toggle = wrapper.get(`[aria-label="${REVIEW_CONSTELLATION_DESIGN_COPY.layout}"]`)
    const buttons = toggle.findAll('button')
    expect(buttons).toHaveLength(2)
    expect(buttons[0]?.attributes('aria-selected')).toBe('true')
    expect(buttons[1]?.text()).toBe(REVIEW_CONSTELLATION_DESIGN_COPY.sourceOrder)
    await buttons[1]?.trigger('click')
    expect(buttons[1]?.attributes('aria-selected')).toBe('true')
    expect(wrapper.findAll('.review-stack-label.source')).toHaveLength(3)
    expect(wrapper.findAll('.review-constellation-edge')).toHaveLength(0)
    const nodes = wrapper.findAll('[data-review-canvas-node]')
    expect(nodes.length).toBeGreaterThan(0)
    const tops = nodes.map(node => parseFloat((node.element as HTMLElement).style.top))
    expect(tops).toEqual([...tops].sort((left, right) => left - right))
  })

  it('keeps global review numbering when switching to Source-order', async () => {
    const wrapper = canvas()
    await wrapper.get(`[aria-label="${REVIEW_CONSTELLATION_DESIGN_COPY.layout}"]`).findAll('button')[1]?.trigger('click')
    await wrapper.get('.review-canvas-tile').trigger('click')
    expect(wrapper.findAll('.review-canvas-step-number').map(node => node.text())).toEqual(['1', '2', '3', '4'])
    await card(wrapper, 'guide').get('.review-canvas-surface').trigger('click')
    expect(lastAnchor(wrapper)).toEqual(sectionOf('guide')?.changedLineRanges[0])
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(3, 4))
  })

  it('counts the steps and starts on the first one', () => {
    const expected = visible('10x')
    const wrapper = canvas()
    expect(wrapper.get('.review-constellation-step').text())
      .toBe(REVIEW_CONSTELLATION_COPY.stepCounter(1, expected.sections.length))
    expect(wrapper.findAll('[aria-current="step"]')).toHaveLength(1)
  })

  it('fits the first paint and exposes step navigation beside the counter', async () => {
    const wrapper = mount(GcReviewConstellation, { props: { analysis: analysis(), density: '10x' } })
    await nextTick()
    expectPlacedNodesFit(wrapper)
    const controls = wrapper.get('[data-review-canvas-pill]')
    expect(controls.findAll('button')).toHaveLength(2)
    expect(controls.get(`[aria-label="${REVIEW_CONSTELLATION_COPY.previousStep}"]`).attributes('disabled')).toBeDefined()
    await controls.get(`[aria-label="${REVIEW_CONSTELLATION_COPY.nextStep}"]`).trigger('click')
    await nextTick()
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(2, 4))
    expect(wrapper.findAll('[data-review-canvas-node][aria-selected="true"]')).toHaveLength(1)
  })

  it('opens with the first step visible below the canvas header at readable zoom', async () => {
    const plan = analysis()
    const runtime = plan.files.find(file => file.id === 'runtime')
    if (runtime?.sectionTree === null || runtime?.sectionTree === undefined) throw new Error('Missing runtime tree')
    const children = Array.from({ length: 24 }, (_, index) => ({ ...runtime.sectionTree!.sections[0]!,
      id: `child-${index}`, title: `Child ${index}`, ranking: { ...runtime.sectionTree!.sections[0]!.ranking, orderRank: index + 1 } }))
    expect(children.length).toBeGreaterThan(0)
    runtime.sectionTree = { sections: [runtime.sectionTree.sections[0]!, ...children],
      branches: children.map((child, index) => ({ parentId: 'handler', childId: child.id, order: index, explanation: 'Review child.' })) }
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    await nextTick()
    const selected = wrapper.get('[data-review-canvas-node][aria-selected="true"]').element as HTMLElement
    const left = parseFloat(selected.style.left)
    expect(left).toBeGreaterThan(VIEWPORT_WIDTH_PX)
    expect(wrapper.findAll('[data-review-canvas-node]').length).toBeGreaterThan(1)
    expect(stageZoom(wrapper)).toBe(REVIEW_CANVAS_MIN_READABLE_ZOOM)
    expectFocusedCardVisible(wrapper)
  })

  it('recenters a fitted top-edge card below the canvas header at minimum zoom', async () => {
    const plan = largeAnalysis()
    const stack = plan.stacks[0]
    if (stack === undefined) throw new Error('Missing review stack')
    plan.fileTree = [{ stackId: stack.id, tree: { branches: plan.files.slice(1).map((file, index) => ({
      parentId: plan.files[index]!.id, childId: file.id, order: index, explanation: file.path,
    })) } }]
    expect(plan.files.length).toBeGreaterThan(REVIEW_CANVAS_WINDOW_THRESHOLD)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '0.1x' } })
    await nextTick()
    api(wrapper).zoomToFit()
    await nextTick()
    expect(stageZoom(wrapper)).toBe(REVIEW_CANVAS_MIN_READABLE_ZOOM)
    const selected = wrapper.get('[data-review-canvas-node][aria-selected="true"]').element as HTMLElement
    const fittedTop = stageTranslate(wrapper).y + Number.parseFloat(selected.style.top) * stageZoom(wrapper)
    expect(fittedTop).toBeGreaterThanOrEqual(0)
    expect(fittedTop).toBeLessThan(REVIEW_CANVAS_FOCUS_INSETS.top)

    await wrapper.setProps({ analysis: { ...plan, summary: 'Updated review plan' } })
    await nextTick()
    await nextTick()
    expect(stageZoom(wrapper)).toBe(REVIEW_CANVAS_MIN_READABLE_ZOOM)
    expectFocusedCardVisible(wrapper)
  })

  it('refits the analysis and centers the selected step when the stack changes', async () => {
    const plan = analysis()
    plan.stacks = [
      reviewStack({ id: 'runtime-stack', title: 'Runtime', explanation: 'Runtime first.', fileIds: ['runtime'] }),
      reviewStack({ id: 'support-stack', title: 'Support', explanation: 'Support next.', fileIds: ['docs', 'bundle'] }),
    ]
    expect(plan.stacks.length).toBeGreaterThan(0)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    api(wrapper).nextStep()
    await nextTick()
    const selectedBefore = wrapper.get('[data-review-canvas-node][aria-selected="true"]').attributes('data-review-canvas-node')
    await wrapper.setProps({ analysis: { ...plan, summary: 'Updated review plan' } })
    await nextTick()
    await nextTick()
    expect(wrapper.get('[data-review-canvas-node][aria-selected="true"]').attributes('data-review-canvas-node')).toBe(selectedBefore)
    expectPlacedNodesFit(wrapper)
    await wrapper.setProps({ selectedStackId: 'support-stack' })
    await nextTick()
    expect(wrapper.get('[data-review-canvas-node][aria-selected="true"]').attributes('data-review-canvas-node')).toBe('section:docs:guide')
    expectFocusedCardVisible(wrapper)
  })

  it('disables the backward card control on the first step and leaves the forward one usable', () => {
    const expected = visible('10x')
    expect(expected.sections.length).toBeGreaterThan(1)
    const wrapper = canvas()
    const first = card(wrapper, 'handler')
    expect(first.get('.review-canvas-step-prev').attributes('disabled')).toBeDefined()
    expect(first.get('.review-canvas-step-prev').attributes('aria-label')).toBe(REVIEW_CONSTELLATION_COPY.previousStep)
    expect(first.get('.review-canvas-step-next').attributes('disabled')).toBeUndefined()
    expect(first.get('.review-canvas-step-next').attributes('aria-label')).toBe(REVIEW_CONSTELLATION_COPY.nextStep)
  })

  it('steps forward from the card, opens the diff and announces the move politely', async () => {
    const total = visible('10x').sections.length
    const wrapper = canvas()
    await card(wrapper, 'handler').get('.review-canvas-step-next').trigger('click')
    expect(lastAnchor(wrapper)).toEqual(sectionOf('validation')?.changedLineRanges[0])
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(2, total))
    expect(announcement(wrapper)).toBe(REVIEW_CONSTELLATION_COPY.movedTo('Validation', 2, total))
  })

  it('jumps file by file and reports itself at the last one', async () => {
    const expected = visible('10x')
    const total = expected.sections.length
    const filesWithSteps = expected.files.filter((file) => (file.sectionTree?.sections.length ?? 0) > 0)
    expect(filesWithSteps.length).toBeGreaterThan(2)
    const wrapper = canvas()
    api(wrapper).nextFile()
    await nextTick()
    expect(lastAnchor(wrapper)).toEqual(sectionOf('guide')?.changedLineRanges[0])
    expect(announcement(wrapper)).toBe(REVIEW_CONSTELLATION_COPY.movedTo('Guide', 3, total))
    api(wrapper).nextFile()
    await nextTick()
    expect(announcement(wrapper)).toBe(REVIEW_CONSTELLATION_COPY.movedTo('Output', total, total))
    api(wrapper).nextFile()
    await nextTick()
    expect(announcement(wrapper)).toBe(REVIEW_CONSTELLATION_COPY.atLastFile)
    api(wrapper).previousFile()
    await nextTick()
    expect(announcement(wrapper)).toBe(REVIEW_CONSTELLATION_COPY.movedTo('Guide', 3, total))
  })

  it('activates the card the reviewer clicks', async () => {
    const wrapper = canvas()
    await card(wrapper, 'guide').get('.review-canvas-surface').trigger('click')
    expect(lastAnchor(wrapper)).toEqual(sectionOf('guide')?.changedLineRanges[0])
    expect(wrapper.get('[aria-current="step"]').attributes('data-review-canvas-card')).toBe('guide')
  })

  it('unfolds every node behind a fold card', async () => {
    const folded = visible('1x')
    expect(folded.foldGroups.length).toBeGreaterThan(0)
    const wrapper = canvas('1x')
    const fold = wrapper.findAllComponents(GcReviewFoldCard)[0]
    expect(fold).toBeDefined()
    if (fold === undefined) throw new Error('Missing fold card')
    const group = fold.props('group')
    expect(group.nodeIds.length).toBeGreaterThan(0)
    expect(fold.text()).toContain(REVIEW_ANALYSIS_COPY.foldCardSummary(group.sectionCount, group.changedLineCount))
    await fold.trigger('click')
    expect(wrapper.emitted('setNodesExpanded')).toEqual([[
      { scope: analysis().scope, nodeIds: group.nodeIds, expanded: true },
    ]])
    expect(wrapper.emitted('setNodeExpanded')).toBeUndefined()
  })

  it('splits a large folded group into bounded expansion requests', () => {
    const wrapper = canvas('1x')
    const fold = wrapper.findAllComponents(GcReviewFoldCard)[0]
    expect(fold).toBeDefined()
    if (fold === undefined) throw new Error('Missing fold card')
    const group = fold.props('group')
    const nodeIds: ReviewNodeId[] = Array.from({ length: REVIEW_NODE_EXPANSION_BATCH_LIMIT + 1 }, (_, index) => (
      { kind: 'file', fileId: `file-${index}` }
    ))
    expect(nodeIds.length).toBeGreaterThan(REVIEW_NODE_EXPANSION_BATCH_LIMIT)

    fold.vm.$emit('unfold', { ...group, nodeIds })

    const batches = (wrapper.emitted('setNodesExpanded') ?? []) as [SetReviewNodesExpandedRequest][]
    expect(batches.length).toBeGreaterThan(0)
    expect(batches).toHaveLength(2)
    expect(batches[0]?.[0]?.nodeIds).toHaveLength(REVIEW_NODE_EXPANSION_BATCH_LIMIT)
    expect(batches[1]?.[0]?.nodeIds).toHaveLength(1)
    expect(batches.every(([request]) => request.expanded)).toBe(true)
    expect(batches.map(([request]) => request.scope)).toEqual([analysis().scope, analysis().scope])
    expect(batches.flatMap(([request]) => request.nodeIds)).toEqual(nodeIds)
    expect(wrapper.emitted('setNodeExpanded')).toBeUndefined()
  })

  it('changes density through the frozen request', async () => {
    const wrapper = canvas()
    const options = wrapper.get(`[aria-label="${REVIEW_DENSITY_COPY.groupLabel}"]`).findAll('[role="tab"]')
    expect(options.length).toBeGreaterThan(1)
    const balanced = options.find((option) => option.text().includes('Standard'))
    expect(balanced).toBeDefined()
    await balanced?.trigger('click')
    expect(wrapper.emitted('setDensity')?.[0]).toEqual([{ providerAccountId: 'account-1', density: '1x' }])
  })

  it('disables density selection while preferences load', async () => {
    const wrapper = mount(GcReviewConstellation, { props: { analysis: analysis(), density: '10x', densityBusy: true } })
    const options = wrapper.get(`[aria-label="${REVIEW_DENSITY_COPY.groupLabel}"]`).findAll('[role="tab"]')
    expect(options).toHaveLength(3)
    expect(options.every((option) => option.attributes('disabled') !== undefined)).toBe(true)
    await options[1]?.trigger('click')
    expect(wrapper.emitted('setDensity')).toBeUndefined()
  })

  it('keeps the selected stack scoped in Skim and opens every stack when requested', async () => {
    const plan = analysis()
    const stacks = [
      reviewStack({ id: 'runtime-only', title: 'Runtime', explanation: 'Runtime first.', fileIds: ['runtime'] }),
      reviewStack({ id: 'docs-only', title: 'Docs', explanation: 'Only the guide.', fileIds: ['docs'] }),
      reviewStack({ id: 'bundle-only', title: 'Bundle', explanation: 'Generated output.', fileIds: ['bundle'] }),
    ]
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: { ...plan, stacks }, density: '10x', selectedStackId: 'docs-only' },
    })
    expect(wrapper.findAll('[data-review-canvas-card]')).toHaveLength(1)
    expect(card(wrapper, 'guide').attributes('aria-current')).toBe('step')
    await wrapper.setProps({ density: '0.1x' })
    expect(wrapper.findAll('.review-stack-label')).toHaveLength(0)
    const fileTiles = wrapper.findAll('[data-review-canvas-file]')
    expect(fileTiles.length).toBeGreaterThan(0)
    expect(fileTiles.map(tile => tile.attributes('data-review-canvas-file'))).toEqual(['docs'])
    await wrapper.setProps({ selectedStackId: null })
    const allTiles = wrapper.findAll('[data-review-canvas-file]')
    expect(allTiles.length).toBeGreaterThan(fileTiles.length)
    expect(allTiles.map(tile => tile.attributes('data-review-canvas-file'))).toEqual(expect.arrayContaining(['runtime', 'docs', 'bundle']))
  })

  it('selects the first planned section when a stack is chosen', async () => {
    const plan = analysis()
    const stack = reviewStack({ id: 'planned-order', title: 'Planned order', explanation: 'Follow the review tree.', fileIds: ['bundle', 'docs', 'runtime'] })
    const wrapper = mount(GcReviewConstellation, {
      props: {
        analysis: {
          ...plan,
          stacks: [stack],
          fileTree: [{ stackId: stack.id, tree: { branches: [
            { parentId: 'runtime', childId: 'docs', order: 0, explanation: 'Read the guide after the handler.' },
            { parentId: 'docs', childId: 'bundle', order: 0, explanation: 'Check generated output last.' },
          ] } }],
        },
        density: '10x',
      },
    })
    await wrapper.get('[data-review-stack="planned-order"]').trigger('click')
    await wrapper.setProps({ selectedStackId: stack.id })
    await nextTick()
    expect(wrapper.emitted('selectStack')?.[0]).toEqual([stack])
    expect(lastAnchor(wrapper)).toEqual(sectionOf('handler')?.changedLineRanges[0])
    await card(wrapper, 'handler').get('.review-canvas-expand').trigger('click')
    await card(wrapper, 'handler').get('.review-canvas-step-next').trigger('click')
    await wrapper.get('[data-review-stack="planned-order"]').trigger('click')
    await nextTick()
    const anchors = wrapper.emitted<[ReviewAnchor]>('selectAnchor') ?? []
    expect(anchors.at(-1)?.[0]).toEqual(sectionOf('handler')?.changedLineRanges[0])
  })

  it('shows a neutral empty state without inline analysis diagnostics', () => {
    const empty = mount(GcReviewConstellation, { props: { analysis: null, density: '1x' } })
    expect(empty.get('.review-constellation-empty').text()).toContain(REVIEW_ANALYSIS_COPY.noPlanBody)
    expect(empty.find('.review-canvas-stage').exists()).toBe(false)
    const busy = mount(GcReviewConstellation, { props: { analysis: null, density: '1x', analyzing: true } })
    expect(busy.find('[data-ui="review-constellation.skeleton"]').exists()).toBe(false)
    expect(empty.find('.review-constellation-error').exists()).toBe(false)
    expect(empty.find('[role="alert"]').exists()).toBe(false)
  })

  it('keeps loaded cards visible without inline progress while saving stacks', () => {
    const wrapper = mount(GcReviewConstellation, { props: {
      analysis: analysis(), density: '1x', analyzing: true,
    } })
    expect(wrapper.find('.review-canvas-stage').exists()).toBe(true)
    expect(wrapper.find('[data-ui="review-constellation.progress"]').exists()).toBe(false)
    expect(wrapper.get('.review-canvas').attributes('aria-busy')).toBeUndefined()
    expect(wrapper.find('.gc-skeleton').exists()).toBe(false)
    expect(wrapper.find('.review-constellation-busy').exists()).toBe(false)
  })

  it('keeps a partial stack free of inline progress until cards arrive', () => {
    const plan = analysis()
    const wrapper = mount(GcReviewConstellation, { props: {
      analysis: { ...plan, stacks: [], files: [], fileTree: [], relations: [] },
      density: '1x', analyzing: true,
    } })
    expect(wrapper.find('[data-ui="review-constellation.skeleton"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="review-constellation.progress"]').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('omits inline sync precompute progress', () => {
    const wrapper = mount(GcReviewConstellation, { props: {
      analysis: null, density: '1x', analyzing: false,
    } })
    expect(wrapper.find('[data-ui="review-constellation.progress"]').exists()).toBe(false)
    expect(wrapper.get('.review-canvas').attributes('aria-busy')).toBeUndefined()
  })

  it('keeps analysis progress in Background jobs', () => {
    const wrapper = mount(GcReviewConstellation, { props: { analysis: null, density: '1x', analyzing: true } })
    expect(wrapper.find('[data-ui="review-constellation.skeleton"]').exists()).toBe(false)
    expect(wrapper.find('progress').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.get('.review-constellation-empty button').attributes('disabled')).toBeDefined()
  })

  it('gives the empty state a primary action that analyzes the pull request', async () => {
    const wrapper = mount(GcReviewConstellation, { props: { analysis: null, density: '1x' } })
    const action = wrapper.get('.review-constellation-empty button')
    expect(action.text()).toBe(REVIEW_ANALYSIS_COPY.analyze)
    expect(action.classes()).toContain('bg-ac')
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
    expect(wrapper.find('.review-rail').exists()).toBe(false)
    await action.trigger('click')
    expect(wrapper.emitted('analyze')).toHaveLength(1)
  })

  it('keeps a missing local clone neutral and leaves recovery to Messages', () => {
    const wrapper = mount(GcReviewConstellation, { props: {
      analysis: null, density: '1x', recovery: 'linkLocalRepository', repositoryUnavailable: true,
    } })
    expect(wrapper.find('.review-constellation-error').exists()).toBe(false)
    expect(wrapper.get('.review-constellation-empty').text()).not.toContain('Local clone required')
    const buttons = wrapper.findAll('.review-constellation-empty button')
    expect(buttons).toHaveLength(0)
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
    expect(wrapper.emitted('linkRepository')).toBeUndefined()
    expect(wrapper.emitted('analyze')).toBeUndefined()
  })

  it('hides retained review cards while repository linking is required and restores them after recovery', async () => {
    const wrapper = mount(GcReviewConstellation, { props: { analysis: analysis(), density: '1x', recovery: null } })
    expect(wrapper.find('.review-rail-stacks').exists()).toBe(true)
    await wrapper.setProps({ recovery: 'linkLocalRepository', repositoryUnavailable: true })
    expect(wrapper.find('.review-rail-stacks').exists()).toBe(false)
    expect(wrapper.find('.review-canvas-stage').exists()).toBe(false)
    expect(wrapper.get('.review-constellation-empty').text()).not.toContain('Local clone required')
    await wrapper.setProps({ recovery: null, repositoryUnavailable: false })
    expect(wrapper.find('.review-rail-stacks').exists()).toBe(true)
  })

  it.each([null, 'linkLocalRepository'] as const)('keeps retained review cards visible when recovery is %s', recovery => {
    const wrapper = mount(GcReviewConstellation, { props: {
      analysis: analysis(), density: '1x', recovery, repositoryUnavailable: false,
    } })
    expect(wrapper.find('.review-rail-stacks').exists()).toBe(true)
    expect(wrapper.find('.review-canvas-stage').exists()).toBe(true)
    expect(wrapper.find('.review-constellation-empty').exists()).toBe(false)
  })

  it('leaves sync recovery to Messages', () => {
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: null, density: '1x', recovery: 'syncAndRetry', hasFailure: true },
    })
    expect(wrapper.findAll('.review-constellation-empty button')).toHaveLength(0)
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
    expect(wrapper.emitted('recover')).toBeUndefined()
    expect(wrapper.emitted('analyze')).toBeUndefined()
  })

  it('leaves failures without a recovery type to Messages', () => {
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: null, density: '1x', recovery: null, hasFailure: true },
    })
    expect(wrapper.find('.review-constellation-empty').exists()).toBe(true)
    expect(wrapper.findAll('.review-constellation-empty button')).toHaveLength(0)
    expect(wrapper.emitted('analyze')).toBeUndefined()
  })

  it('keeps the canvas action focused on analysis while recovery is pending', async () => {
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: null, density: '1x' },
    })
    const action = wrapper.get('.review-constellation-empty button')
    expect(action.text()).toBe(REVIEW_ANALYSIS_COPY.analyze)
    await action.trigger('click')
    expect(wrapper.emitted('analyze')).toHaveLength(1)
    expect(wrapper.emitted('recover')).toBeUndefined()
    await wrapper.setProps({ analyzing: true })
    expect(wrapper.get('.review-constellation-empty button').text()).toBe(REVIEW_ANALYSIS_COPY.analyze)
    expect(wrapper.get('.review-constellation-empty button').attributes('disabled')).toBeDefined()
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
  })

  it('keeps failed file diff text out of collapsed and expanded canvas cards', async () => {
    const raw = "store operation 'review_analysis_save' has no column"
    const wrapper = mount(GcReviewConstellation, {
      props: {
        analysis: analysis(),
        density: '10x',
        fileDiffs: { runtime: { diff: null, loading: false, error: raw } },
      },
    })
    expect(wrapper.text()).not.toContain(raw)
    expect(card(wrapper, 'handler').text()).not.toContain(REVIEW_CANVAS_NODE_COPY.diffUnavailable)
    await card(wrapper, 'handler').get('.review-canvas-expand').trigger('click')
    expect(card(wrapper, 'handler').text()).not.toContain(REVIEW_CANVAS_NODE_COPY.diffUnavailable)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(raw)
  })

  it('mounts only the nodes near the viewport once the graph passes the windowing threshold', async () => {
    const plan = largeAnalysis()
    const expected = visible('10x', plan)
    const total = expected.sections.length
    expect(total).toBeGreaterThan(REVIEW_CANVAS_WINDOW_THRESHOLD)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    await wrapper.get('[data-review-canvas-node="section:file-0:section-0"] .review-canvas-tile').trigger('click')
    await nextTick()
    const rendered = wrapper.findAll('[data-review-canvas-node]')
    expect(rendered.length).toBeGreaterThan(0)
    expect(rendered.length).toBeLessThan(total)
    expect(rendered.length).toBeLessThanOrEqual(REVIEW_CANVAS_MAX_RENDERED_NODES)
    expect(wrapper.find('[data-review-canvas-node="section:file-0:section-0"]').exists()).toBe(true)
    expect(wrapper.find(`[data-review-canvas-node="section:file-${LARGE_FILE_COUNT - 1}:section-${LARGE_FILE_COUNT - 1}"]`).exists()).toBe(false)
    expect(wrapper.find('.review-canvas-minimap-slot').exists()).toBe(false)
    expect(wrapper.find(`[aria-label="${CANVAS_ARIA.minimapToggle}"]`).exists()).toBe(true)
  })

  it('culls tree edges when one visible card has hundreds of offscreen children', async () => {
    const requestedSections = REVIEW_CANVAS_MAX_RENDERED_EDGES + 1
    const sourceFile = largeFile(0)
    const section = sourceFile.sectionTree?.sections[0]
    if (section === undefined || sourceFile.sectionTree === null) throw new Error('Missing source section')
    const sections = Array.from({ length: requestedSections }, (_, index) => ({
      ...section,
      id: `section-${index}`,
      title: `Section ${index}`,
    }))
    const files = [{
      ...sourceFile,
      sectionTree: { ...sourceFile.sectionTree, sections, branches: sections.slice(1).map((child, index) => ({
        parentId: sections[0]!.id, childId: child.id, order: index, explanation: `Review ${child.title}.`,
      })) },
    }]
    const plan = {
      ...largeAnalysis(),
      files,
      stacks: [reviewStack({ id: 'everything', title: 'Everything', explanation: 'Overview.', fileIds: [sourceFile.id] })],
    }
    expect(sections).toHaveLength(requestedSections)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    api(wrapper).zoomToFit()
    await nextTick()
    api(wrapper).selectNode({ kind: 'section', fileId: sourceFile.id, sectionId: sections[0]!.id })
    await nextTick()

    const renderedEdges = wrapper.findAll('.review-constellation-edge')
    expect(wrapper.find(`[data-review-canvas-node="section:${sourceFile.id}:${sections[0]!.id}"]`).exists()).toBe(true)
    expect(wrapper.find(`[data-review-canvas-node="section:${sourceFile.id}:${sections[requestedSections - 1]!.id}"]`).exists()).toBe(false)
    expect(renderedEdges).toHaveLength(0)
  })

  it('keeps narrow viewport rail declarations separate from the base layout', () => {
    expect(constellationDeclarations('.review-rail', NARROW_VIEWPORT_MEDIA)).toMatchObject({
      display: 'none',
    })
    expect(constellationDeclarations('.review-constellation', NARROW_VIEWPORT_MEDIA)).toMatchObject({
      'grid-template-columns': 'minmax(0, 1fr)',
    })
  })

  it('detects a missing base rail display declaration despite a media override', () => {
    const styles = constellationStyles()
    expect(constellationDeclarations('.review-rail', undefined, styles)).toMatchObject({ display: 'flex' })
    let removedDeclarations = 0
    styles.walkRules('.review-rail', (rule) => {
      if (rule.parent !== styles) return
      rule.each((node) => {
        if (node.type !== 'decl' || node.prop !== 'display') return
        node.remove()
        removedDeclarations += 1
      })
    })
    expect(removedDeclarations).toBe(1)
    const declarations = constellationDeclarations('.review-rail', undefined, styles)
    expect(declarations).not.toHaveProperty('display')
    expect(declarations).not.toMatchObject({ display: 'flex' })
    expect(constellationDeclarations('.review-rail', NARROW_VIEWPORT_MEDIA, styles)).toMatchObject({
      display: 'none',
    })
  })

  it('NGG-934 contains overflowing stacks with the minimap inside the canvas through navigation', async () => {
    const plan = largeAnalysis()
    plan.stacks = plan.files.map((file) => reviewStack({
      id: `stack-${file.id}`,
      title: file.path,
      explanation: file.path,
      fileIds: [file.id],
    }))
    plan.fileTree = plan.stacks.map((stack) => ({ stackId: stack.id, tree: { branches: [] } }))
    expect(plan.files.length).toBeGreaterThanOrEqual(REVIEW_CANVAS_MINIMAP.minNodes)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    expect(constellationDeclarations('.review-constellation')).toMatchObject({
      display: 'grid', height: '100%', 'min-height': '0', 'grid-template-rows': 'minmax(0, 1fr)',
    })
    expect(constellationDeclarations('.review-rail')).toMatchObject({
      display: 'flex', 'flex-direction': 'column', 'min-height': '0',
    })
    expect(constellationDeclarations('.review-rail-stacks')).toMatchObject({
      'min-height': '0', flex: '1 1 auto', 'overflow-y': 'auto',
    })
    expect(constellationDeclarations('.review-canvas-minimap-slot')).toMatchObject({
      position: 'absolute', background: 'var(--gc-panel)',
    })
    await nextTick()
    const toggle = wrapper.get(`[aria-label="${CANVAS_ARIA.minimapToggle}"]`)
    expect(toggle.attributes('aria-expanded')).toBe('false')
    await toggle.trigger('click')
    const minimap = wrapper.get('.review-canvas-minimap-slot')
    expect(minimap.element.closest('.review-canvas')).toBe(canvasElement(wrapper))
    expect(minimap.element.closest('.review-rail')).toBeNull()
    api(wrapper).zoomToFit()
    await nextTick()
    api(wrapper).nextFile()
    await nextTick()
    expect(toggle.attributes('aria-expanded')).toBe('true')
    await toggle.trigger('click')
    expect(toggle.attributes('aria-expanded')).toBe('false')
    expect(wrapper.find('.review-canvas-minimap-slot').exists()).toBe(false)
    await toggle.trigger('click')
    expect(toggle.attributes('aria-expanded')).toBe('true')
    expect(wrapper.find('.review-canvas-minimap-slot').exists()).toBe(true)
  })

  it('pans the stage from a canvas drag and captures the pointer', async () => {
    const wrapper = canvas()
    const element = canvasElement(wrapper)
    const capture = vi.fn()
    element.setPointerCapture = capture
    await nextTick()
    const initial = stageTranslate(wrapper)
    element.dispatchEvent(pointerEvent('pointerdown', { pointerId: POINTER_ID, clientX: DRAG_ORIGIN_X, clientY: DRAG_ORIGIN_Y, buttons: 1 }))
    element.dispatchEvent(pointerEvent('pointermove', { pointerId: POINTER_ID, clientX: DRAG_ORIGIN_X + DRAG_DISTANCE_X, clientY: DRAG_ORIGIN_Y + DRAG_DISTANCE_Y, buttons: 1 }))
    element.dispatchEvent(pointerEvent('pointerup', { pointerId: POINTER_ID, clientX: DRAG_ORIGIN_X + DRAG_DISTANCE_X, clientY: DRAG_ORIGIN_Y + DRAG_DISTANCE_Y, buttons: 1 }))
    await nextTick()
    expect(capture).toHaveBeenCalledWith(POINTER_ID)
    const moved = stageTranslate(wrapper)
    expect(moved.x).toBeCloseTo(Math.min(0, initial.x + DRAG_DISTANCE_X))
    expect(moved.y).toBeCloseTo(initial.y)
  })

  it('keeps a tremble under the drag threshold from stealing the card click', async () => {
    const wrapper = canvas()
    const element = canvasElement(wrapper)
    await nextTick()
    await nextTick()
    const before = stageTransform(wrapper)
    element.dispatchEvent(pointerEvent('pointerdown', { pointerId: POINTER_ID, clientX: DRAG_ORIGIN_X, clientY: DRAG_ORIGIN_Y, buttons: 1 }))
    element.dispatchEvent(pointerEvent('pointermove', { pointerId: POINTER_ID, clientX: DRAG_ORIGIN_X + TREMBLE_PX, clientY: DRAG_ORIGIN_Y + TREMBLE_PX, buttons: 1 }))
    element.dispatchEvent(pointerEvent('pointerup', { pointerId: POINTER_ID, clientX: DRAG_ORIGIN_X + TREMBLE_PX, clientY: DRAG_ORIGIN_Y + TREMBLE_PX, buttons: 1 }))
    await nextTick()
    expect(stageTransform(wrapper)).toBe(before)
    await card(wrapper, 'guide').get('.review-canvas-surface').trigger('click')
    expect(lastAnchor(wrapper)).toEqual(sectionOf('guide')?.changedLineRanges[0])
  })

  it('zooms on a modified wheel and pans on a plain one, never scrolling the canvas', async () => {
    const wrapper = canvas()
    await nextTick()
    await nextTick()
    const element = canvasElement(wrapper)
    const zoom = wheelEvent(-WHEEL_DELTA_PX, true)
    element.dispatchEvent(zoom)
    await nextTick()
    expect(zoom.defaultPrevented).toBe(true)
    expect(element.scrollTop).toBe(0)
    expect(stageZoom(wrapper)).toBeCloseTo(REVIEW_CANVAS_ZOOM_STEP)
    expect(wrapper.get('.review-canvas-zoom').attributes('aria-label'))
      .toBe(REVIEW_CANVAS_ARIA.zoomPercent(Math.round(REVIEW_CANVAS_ZOOM_STEP * PERCENT)))
    const zoomedTranslate = stageTranslate(wrapper)
    const pan = wheelEvent(WHEEL_DELTA_PX, false)
    element.dispatchEvent(pan)
    await nextTick()
    expect(pan.defaultPrevented).toBe(true)
    expect(element.scrollTop).toBe(0)
    const pannedTranslate = stageTranslate(wrapper)
    expect(pannedTranslate.x).toBeCloseTo(0)
    expect(pannedTranslate.y).toBeLessThan(zoomedTranslate.y)
  })

  it('scales card boxes and text together around the pointer without CSS zoom', async () => {
    const wrapper = canvas()
    await nextTick()
    await nextTick()
    const node = wrapper.get('[data-review-canvas-card="handler"]').element.closest<HTMLElement>('[data-review-canvas-node]')
    expect(node).not.toBeNull()
    if (node === null) throw new Error('Missing review canvas node')
    const left = Number.parseFloat(node.style.left)
    const top = Number.parseFloat(node.style.top)
    const width = Number.parseFloat(node.style.width)
    const height = Number.parseFloat(node.style.height)
    const before = stageTranslate(wrapper)
    const stage = wrapper.get('.review-canvas-stage')
    expect(stageZoom(wrapper)).toBe(1)
    expect((stage.element as HTMLElement).style.transform).toContain('scale(1)')

    canvasElement(wrapper).dispatchEvent(wheelEvent(-WHEEL_DELTA_PX, true))
    await nextTick()

    const zoom = stageZoom(wrapper)
    const after = stageTranslate(wrapper)
    expect(zoom).toBeCloseTo(REVIEW_CANVAS_ZOOM_STEP)
    expect(stageTransform(wrapper)).toContain('scale(')
    expect((stage.element as HTMLElement).style.zoom).toBe('')
    const pixelRatio = window.devicePixelRatio
    expect(pixelRatio).toBeGreaterThan(0)
    const anchoredX = VIEWPORT_WIDTH_PX / 2 + (before.x - VIEWPORT_WIDTH_PX / 2) * zoom
    const anchoredY = VIEWPORT_HEIGHT_PX / 2 + (before.y - VIEWPORT_HEIGHT_PX / 2) * zoom
    const widthAtZoom = Number.parseFloat((stage.element as HTMLElement).style.width) * zoom
    const heightAtZoom = Number.parseFloat((stage.element as HTMLElement).style.height) * zoom
    expect(after.x + left * zoom).toBeCloseTo(Math.round(clampedPointerOffset(anchoredX, widthAtZoom, VIEWPORT_WIDTH_PX) * pixelRatio) / pixelRatio + left * zoom)
    expect(after.y + top * zoom).toBeCloseTo(Math.round(clampedPointerOffset(anchoredY, heightAtZoom, VIEWPORT_HEIGHT_PX) * pixelRatio) / pixelRatio + top * zoom)
    expect(width * zoom).toBeGreaterThan(width)
    expect(height * zoom).toBeGreaterThan(height)
  })

  it('does not let a delayed first measurement overwrite premeasurement zoom', async () => {
    vi.stubGlobal('ResizeObserver', DelayedResizeObserverStub)
    const wrapper = canvas()
    api(wrapper).zoomIn()
    DelayedResizeObserverStub.flush()
    await nextTick()
    expect(stageZoom(wrapper)).toBeCloseTo(REVIEW_CANVAS_ZOOM_STEP)
  })

  it('drives relation-edge opacity through a custom property so the active class always wins', async () => {
    const wrapper = mount(GcReviewConstellation, { props: { analysis: analysisWithRelation(), density: '10x' } })
    await wrapper.get('[data-review-canvas-node="section:runtime:handler"]').trigger('mouseenter')
    const edge = wrapper.get('.review-constellation-relation-edge')
    const style = edge.attributes('style') ?? ''
    expect(style).not.toMatch(/(?:^|;)\s*opacity\s*:/)
    expect(style).toContain(`${REVIEW_CANVAS_RELATION_EDGE_OPACITY_VAR}:`)
    expect(style).toContain(String(reviewRelationKindOpacity(RELATION_EDGE_TEST_KIND)))
    const runtimeNode = wrapper.get('[data-review-canvas-node="section:runtime:handler"]')
    await runtimeNode.trigger('mouseenter')
    expect(edge.classes()).toContain('active')
    expect(edge.attributes('style')).toBe(style)
  })

  it('carries no relation-status line when nothing was dropped or overflowed', () => {
    const wrapper = canvas()
    expect(wrapper.findAll('[data-review-canvas-relation-status]')).toHaveLength(0)
  })

  it('keeps relation truncation diagnostics out of the canvas UI', () => {
    const dropped = mount(GcReviewConstellation, { props: { analysis: droppedRelationAnalysis(), density: '10x' } })
    const overflow = mount(GcReviewConstellation, { props: { analysis: overflowRelationAnalysis(), density: '10x' } })
    expect(dropped.findAll('[data-review-canvas-relation-status]')).toHaveLength(0)
    expect(overflow.findAll('[data-review-canvas-relation-status]')).toHaveLength(0)
  })

  it('carries no glyph pager and no floating step cluster', () => {
    const wrapper = canvas()
    const text = wrapper.text()
    expect(text.length).toBeGreaterThan(0)
    for (const glyph of ['‹', '›', '«', '»', '⌄', '▾', '✕', '✓']) expect(text).not.toContain(glyph)
    expect(wrapper.findAll('[data-review-constellation-control]')).toHaveLength(0)
    const stepper = card(wrapper, 'handler').get('.review-canvas-step-next')
    expect(stepper.text()).toBe('')
    expect(stepper.find('svg').exists()).toBe(true)
  })

  it('expands a node in place and renders the shared diff inside the card', async () => {
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: analysis(), density: '10x', fileDiffs: { docs: { diff: diffOf('docs/request.md'), loading: false, error: null } } },
    })
    const guide = card(wrapper, 'guide')
    expect(guide.find('[data-review-canvas-diff]').exists()).toBe(false)
    await guide.get('.review-canvas-expand').trigger('click')
    const expanded = card(wrapper, 'guide')
    expect(expanded.get('.review-canvas-expand').attributes('aria-expanded')).toBe('true')
    expect(expanded.find('[data-review-canvas-diff]').exists()).toBe(true)
    expect(expanded.find('.diff-viewport').exists()).toBe(true)
    expect(expanded.findAllComponents(GcDiffLine).length).toBeGreaterThan(0)
    const node = wrapper.get('[data-review-canvas-node="section:docs:guide"]')
    expect(node.attributes('style')).toContain(`width: ${REVIEW_CANVAS_EXPANDED_CARD_MAX_WIDTH_PX}px`)
    expect(node.classes()).toContain('expanded')
  })

  it('keeps an expanded card at its final size while its file diff loads', async () => {
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: analysis(), density: '10x', fileDiffs: { docs: { diff: null, loading: true, error: null } } },
    })
    await card(wrapper, 'guide').get('.review-canvas-expand').trigger('click')
    const node = wrapper.get('[data-review-canvas-node="section:docs:guide"]')
    const sizeBefore = node.attributes('style')
    const pending = card(wrapper, 'guide').get('[data-review-canvas-diff]')
    expect(pending.attributes('aria-busy')).toBeUndefined()
    expect(pending.find('.review-canvas-expanded-pending').exists()).toBe(false)
    expect(pending.find('.diff-viewport').exists()).toBe(false)

    await wrapper.setProps({ fileDiffs: { docs: { diff: diffOf('docs/request.md'), loading: false, error: null } } })
    expect(node.attributes('style')).toBe(sizeBefore)
    expect(card(wrapper, 'guide').get('[data-review-canvas-diff]').attributes('aria-busy')).toBeUndefined()
    expect(card(wrapper, 'guide').find('.review-canvas-expanded-pending').exists()).toBe(false)
    expect(card(wrapper, 'guide').find('.diff-viewport').exists()).toBe(true)
  })

  it('scopes the expanded diff to the node changed ranges and reveals the rest on demand', async () => {
    const guideRanges = sectionOf('guide')?.changedLineRanges ?? []
    const diff = diffWithScopedHunks('docs/request.md')
    const coveredMarkers = [GUIDE_HUNK_MARKER]
    const hiddenMarkers = [UNRELATED_HUNK_MARKER]
    expect(guideRanges.length).toBeGreaterThan(0)
    expect(coveredMarkers.length).toBeGreaterThan(0)
    expect(diff.hunks.length).toBeGreaterThan(coveredMarkers.length)
    expect(hiddenMarkers.length).toBe(diff.hunks.length - coveredMarkers.length)

    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: analysis(), density: '10x', fileDiffs: { docs: { diff, loading: false, error: null } } },
    })
    await card(wrapper, 'guide').get('.review-canvas-expand').trigger('click')
    const scoped = card(wrapper, 'guide')
    for (const marker of coveredMarkers) expect(scoped.text()).toContain(marker)
    for (const marker of hiddenMarkers) expect(scoped.text()).not.toContain(marker)
    expect(scoped.text()).toContain(REVIEW_SCOPED_DIFF_COPY.hiddenHunks(hiddenMarkers.length))

    const reveal = scoped.findAll('button').find((button) => button.text() === REVIEW_SCOPED_DIFF_COPY.reveal)
    expect(reveal).toBeDefined()
    await reveal!.trigger('click')
    const revealed = card(wrapper, 'guide')
    for (const marker of [...coveredMarkers, ...hiddenMarkers]) expect(revealed.text()).toContain(marker)
  })

  it('opens the comment composer from a line inside the expanded card', async () => {
    const wrapper = mount(GcReviewConstellation, {
      props: {
        analysis: analysis(),
        density: '10x',
        fileDiffs: { docs: { diff: diffOf('docs/request.md'), loading: false, error: null } },
        reviewTabId: 'tab-1',
        baseOid,
        headOid,
        localAnalysisMode: true,
      },
    })
    await card(wrapper, 'guide').get('.review-canvas-expand').trigger('click')
    const affordances = card(wrapper, 'guide').findAll('.line-comment-affordance')
    expect(affordances.length).toBeGreaterThan(0)
    await affordances[0]?.trigger('click')
    expect(card(wrapper, 'guide').find('[data-ui="pr-comment-composer"]').exists()).toBe(true)
  })

  it.each([15, 16])('opens the full diff for a card with %s logical lines', async (lineCount) => {
    const diff = diffWithLineCount('docs/request.md', lineCount)
    expect(diff.hunks.flatMap(hunk => hunk.lines).length).toBeGreaterThan(0)
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: analysis(), density: '10x', fileDiffs: { docs: { diff, loading: false, error: null } } },
    })
    await card(wrapper, 'guide').get('.review-canvas-expand').trigger('click')
    const trigger = card(wrapper, 'guide').find('.review-canvas-open-detail')
    expect(trigger.exists()).toBe(true)
    await trigger.trigger('click')
    expect(wrapper.emitted('openFullDiff')).toHaveLength(1)
    expect(wrapper.emitted('openFullDiff')?.[0]?.[0]).toEqual({ path: 'docs/request.md', anchor: sectionOf('guide')?.changedLineRanges[0] })
  })

  it('scrolls the expanded diff under the wheel and never pans the canvas from inside a card', async () => {
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: analysis(), density: '10x', fileDiffs: { docs: { diff: diffOf('docs/request.md'), loading: false, error: null } } },
    })
    await card(wrapper, 'guide').get('.review-canvas-expand').trigger('click')
    const viewport = card(wrapper, 'guide').get('.diff-viewport').element as HTMLElement
    Object.defineProperty(viewport, 'scrollHeight', { value: DIFF_SCROLL_HEIGHT_PX, configurable: true })
    Object.defineProperty(viewport, 'clientHeight', { value: DIFF_CLIENT_HEIGHT_PX, configurable: true })
    const resting = stageTransform(wrapper)
    const consumed = wheelEvent(WHEEL_DELTA_PX, false)
    viewport.dispatchEvent(consumed)
    await nextTick()
    expect(consumed.defaultPrevented).toBe(false)
    expect(stageTransform(wrapper)).toBe(resting)
    viewport.scrollTop = 0
    const overflowing = wheelEvent(-WHEEL_DELTA_PX, false)
    viewport.dispatchEvent(overflowing)
    await nextTick()
    expect(overflowing.defaultPrevented).toBe(true)
    expect(stageTransform(wrapper)).toBe(resting)
  })

  it('never pans the canvas from a wheel over a node without scrollable content', async () => {
    const wrapper = canvas()
    await nextTick()
    await nextTick()
    for (let step = 0; step < 3; step += 1) api(wrapper).zoomOut()
    await nextTick()
    const tile = wrapper.get('.review-canvas-tile').element
    const resting = stageTransform(wrapper)
    const wheel = wheelEvent(WHEEL_DELTA_PX, false)
    tile.dispatchEvent(wheel)
    await nextTick()
    expect(wheel.defaultPrevented).toBe(true)
    expect(stageTransform(wrapper)).toBe(resting)
  })

  it('scrolls the card preview under the wheel instead of panning the canvas', async () => {
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: analysis(), density: '10x', fileDiffs: { docs: { diff: diffOf('docs/request.md'), loading: false, error: null } } },
    })
    await nextTick()
    api(wrapper).nextFile()
    await nextTick()
    await nextTick()
    const preview = card(wrapper, 'guide').get('.review-canvas-preview').element as HTMLElement
    Object.defineProperty(preview, 'scrollHeight', { value: DIFF_SCROLL_HEIGHT_PX, configurable: true })
    Object.defineProperty(preview, 'clientHeight', { value: DIFF_CLIENT_HEIGHT_PX, configurable: true })
    const line = preview.querySelector('.diff-line') ?? preview
    const resting = stageTransform(wrapper)
    const consumed = wheelEvent(WHEEL_DELTA_PX, false)
    line.dispatchEvent(consumed)
    await nextTick()
    expect(consumed.defaultPrevented).toBe(false)
    expect(stageTransform(wrapper)).toBe(resting)
    const atTop = wheelEvent(-WHEEL_DELTA_PX, false)
    line.dispatchEvent(atTop)
    await nextTick()
    expect(atTop.defaultPrevented).toBe(true)
    expect(stageTransform(wrapper)).toBe(resting)
  })

  it('keeps a manual canvas position when an unrelated diff arrives', async () => {
    const wrapper = canvas()
    await nextTick()
    await nextTick()
    const canvasNode = canvasElement(wrapper)
    canvasNode.dispatchEvent(wheelEvent(WHEEL_DELTA_PX, false))
    await nextTick()
    const panned = stageTransform(wrapper)
    await wrapper.setProps({ fileDiffs: { docs: { diff: diffOf('docs/request.md'), loading: false, error: null } } })
    await nextTick()
    expect(stageTransform(wrapper)).toBe(panned)
  })

  it('steps to the next section even when the current expanded section has multiple anchors', async () => {
    expect(sectionOf('handler')?.changedLineRanges).toHaveLength(2)
    const wrapper = canvas()
    await card(wrapper, 'handler').get('.review-canvas-expand').trigger('click')
    await card(wrapper, 'handler').get('.review-canvas-step-next').trigger('click')
    expect(lastAnchor(wrapper)).toEqual(sectionOf('validation')?.changedLineRanges[0])
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(2, 4))
  })

  it('crosses into the next stack when the last node of the selected one is stepped past', async () => {
    const plan = analysis()
    const stacks = [
      reviewStack({ id: 'docs-only', title: 'Docs', explanation: 'Only the guide.', fileIds: ['docs'] }),
      reviewStack({ id: 'bundle-only', title: 'Bundle', explanation: 'Only the bundle.', fileIds: ['bundle'] }),
    ]
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: { ...plan, files: plan.files.filter(file => file.id !== 'runtime'), stacks }, density: '10x', selectedStackId: 'docs-only' },
    })
    expect(wrapper.findAll('[data-review-canvas-card]')).toHaveLength(1)
    const guide = card(wrapper, 'guide')
    expect(guide.get('.review-canvas-step-prev').attributes('disabled')).toBeDefined()
    await guide.get('.review-canvas-step-next').trigger('click')
    expect(wrapper.emitted('selectStack')?.[0]).toEqual([stacks[1]])
    await wrapper.setProps({ selectedStackId: 'bundle-only' })
    await nextTick()
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(1, 1))
  })
})

describe('constellation QA regressions', () => {
  it('uses bounded compact tiles for every card kind below readable zoom and restores details on activation', async () => {
    const wrapper = canvas('1x')
    await nextTick()
    const nodes = wrapper.findAll('[data-review-canvas-node]')
    expect(nodes.length).toBeGreaterThan(2)
    expect(wrapper.find('[data-review-fold]').exists()).toBe(true)
    for (let step = 0; step < 3; step += 1) api(wrapper).zoomOut()
    await nextTick()
    const tiles = wrapper.findAll('.review-canvas-tile')
    expect(tiles).toHaveLength(nodes.length)
    expect(wrapper.findAll('.review-canvas-surface')).toHaveLength(0)
    expect(wrapper.findAll('.review-fold-badges')).toHaveLength(0)
    expect(wrapper.findAll('.review-constellation-view')).toHaveLength(1)
    const section = wrapper.get('[data-review-canvas-node="section:runtime:handler"] .review-canvas-tile')
    expect(section.attributes('aria-label')).toBe('request.ts')
    await section.trigger('click')
    expect(stageZoom(wrapper)).toBe(1)
    expect(wrapper.find('[data-review-canvas-card="handler"]').exists()).toBe(true)
    expect(lastAnchor(wrapper)).toEqual(sectionOf('handler')?.changedLineRanges[0])
  })

  it('draws only relations incident to the hovered or focused node', async () => {
    const plan = analysisWithRelation()
    plan.relations = [...plan.relations, {
      fromNodeId: { kind: 'file', fileId: 'bundle' },
      toNodeId: { kind: 'file', fileId: 'docs' },
      kind: RELATION_EDGE_TEST_KIND,
      weight: REVIEW_RELATION_KIND_WEIGHTS[RELATION_EDGE_TEST_KIND],
      evidence: { kind: 'sharedSymbol', symbol: 'other' },
    }]
    expect(plan.relations.length).toBeGreaterThan(1)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    expect(wrapper.findAll('.review-constellation-relation-edge')).toHaveLength(1)
    const runtime = wrapper.get('[data-review-canvas-node="section:runtime:handler"]')
    await runtime.trigger('mouseenter')
    expect(wrapper.findAll('.review-constellation-relation-edge')).toHaveLength(1)
    expect(wrapper.get('.review-constellation-relation-edge').classes()).toContain('active')
    await runtime.trigger('mouseleave')
    expect(wrapper.findAll('.review-constellation-relation-edge')).toHaveLength(1)
  })

  it('bounds the nearest rendered relations for a focused high-degree node', async () => {
    const plan = focusedOverflowRelationAnalysis()
    expect(plan.relations.length).toBeGreaterThan(REVIEW_CANVAS_MAX_RENDERED_RELATION_EDGES)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    api(wrapper).zoomToFit()
    await nextTick()
    const focus = wrapper.get('[data-review-canvas-node="section:file-0:section-0"]')
    await focus.trigger('mouseenter')
    const rendered = wrapper.findAll('.review-constellation-relation-edge')
    expect(rendered.length).toBeGreaterThan(0)
    const renderedIds = rendered.map((edge) => edge.attributes('data-review-canvas-relation-edge'))
    expect(new Set(renderedIds).size).toBe(rendered.length)
    expect(rendered.length).toBeLessThanOrEqual(REVIEW_CANVAS_MAX_RENDERED_RELATION_EDGES)
  })

  it('omits a focused relation when both endpoints are outside the actual viewport', async () => {
    const plan = largeAnalysis()
    plan.relations = [{
      fromNodeId: { kind: 'file', fileId: 'file-0' },
      toNodeId: { kind: 'file', fileId: 'file-1' },
      kind: RELATION_EDGE_TEST_KIND,
      weight: REVIEW_RELATION_KIND_WEIGHTS[RELATION_EDGE_TEST_KIND],
      evidence: { kind: 'sharedSymbol', symbol: 'shared' },
    }]
    expect(plan.files.length).toBeGreaterThanOrEqual(REVIEW_CANVAS_MINIMAP.minNodes)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    await wrapper.get('[data-review-canvas-node="section:file-0:section-0"]').trigger('mouseenter')
    expect(wrapper.findAll('.review-constellation-relation-edge')).toHaveLength(1)
    await wrapper.get('[data-review-canvas-node="section:file-0:section-0"] .review-canvas-tile').trigger('click')
    canvasElement(wrapper).dispatchEvent(new WheelEvent('wheel', { deltaX: 100000, bubbles: true, cancelable: true }))
    await nextTick()
    expect(wrapper.findAll('.review-constellation-relation-edge')).toHaveLength(0)
  })

  it('bounds mounted compact cards and restores offscreen steps through navigation', async () => {
    const files = Array.from({ length: REVIEW_CANVAS_MAX_RENDERED_NODES + 2 }, (_, index) => largeFile(index))
    const plan = {
      ...largeAnalysis(),
      files,
      stacks: [reviewStack({ id: 'everything', title: 'Everything', explanation: 'Overview.', fileIds: files.map((file) => file.id) })],
    }
    const expected = visible('10x', plan)
    const population = expected.sections.length
    expect(population).toBeGreaterThan(REVIEW_CANVAS_MAX_RENDERED_NODES)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    api(wrapper).zoomToFit()
    await nextTick()
    expect(wrapper.find('[data-review-canvas-node="section:file-0:section-0"]').exists()).toBe(true)
    expect(wrapper.find(`[data-review-canvas-node="section:file-${files.length - 1}:section-${files.length - 1}"]`).exists()).toBe(false)
    expect(wrapper.findAll('.review-canvas-tile').length).toBeGreaterThan(0)
    expect(wrapper.findAll('.review-canvas-tile').length).toBeLessThanOrEqual(REVIEW_CANVAS_MAX_RENDERED_NODES)
    const overview = wrapper.findAll('.review-canvas-overview')
    expect(overview.length).toBeGreaterThan(0)
    expect(overview.length).toBeLessThanOrEqual(3)
    for (const path of overview) {
      expect(path.attributes('fill')).toBe('var(--gc-review-node-bg)')
      expect(path.attributes('stroke')).toMatch(/^var\(--gc-review-(primary|secondary|skim)\)$/)
      expect(path.attributes('stroke-width')).toBe('var(--gc-size-2)')
    }
    expect(overview.reduce((total, path) => {
      const commands = path.attributes('d')
      if (commands === undefined) throw new Error('Missing overview path commands')
      return total + (commands.match(/M /g)?.length ?? 0)
    }, 0)).toBe(population)
    const initiallyMounted = new Set(wrapper.findAll('[data-review-canvas-node]').map((node) => node.attributes('data-review-canvas-node')))
    expect(initiallyMounted.size).toBeLessThanOrEqual(REVIEW_CANVAS_MAX_RENDERED_NODES)
    expect(expected.sections.length).toBeGreaterThan(1)
    for (let step = 1; step < expected.sections.length; step += 1) api(wrapper).nextFile()
    await nextTick()
    await nextTick()
    const selected = wrapper.get('[data-review-canvas-node][aria-selected="true"]')
    const selectedId = selected.attributes('data-review-canvas-node')
    expect(initiallyMounted.has(selectedId)).toBe(false)
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(expected.sections.length, expected.sections.length))
    api(wrapper).zoomToFit()
    await nextTick()
    expect(wrapper.findAll('.review-canvas-tile').length).toBeLessThanOrEqual(REVIEW_CANVAS_MAX_RENDERED_NODES)
    expect(stageZoom(wrapper)).toBe(REVIEW_CANVAS_MIN_READABLE_ZOOM)
    expect(wrapper.find(`[data-review-canvas-node="${selectedId}"]`).exists()).toBe(true)
    api(wrapper).previousFile()
    await nextTick()
    await nextTick()
    const previous = wrapper.get('[data-review-canvas-node][aria-selected="true"]')
    expect(initiallyMounted.has(previous.attributes('data-review-canvas-node'))).toBe(false)
    expect(previous.attributes('data-review-canvas-node')).not.toBe(selectedId)
    expect(previous.find('[data-review-canvas-card]').exists()).toBe(true)
    expect(stageZoom(wrapper)).toBe(1)
  })

  it.each(['nextStep', 'nextFile'] as const)('restores readable centered details on %s when the target is already inside the fitted viewport', async (navigate) => {
    const plan = largeAnalysis()
    const population = visible('10x', plan)
    expect(population.sections.length).toBeGreaterThan(1)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    api(wrapper).zoomToFit()
    await nextTick()
    expect(wrapper.findAll('.review-canvas-tile').length).toBeGreaterThan(1)
    api(wrapper)[navigate]()
    await nextTick()
    await nextTick()
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(2, population.sections.length))
    expect(stageZoom(wrapper)).toBe(1)
    const selected = wrapper.get('[data-review-canvas-node][aria-selected="true"]')
    expect(selected.find('[data-review-canvas-card]').exists()).toBe(true)
    const node = selected.element as HTMLElement
    const pan = stageTranslate(wrapper)
    expect(parseFloat(node.style.left) + parseFloat(node.style.width) / 2 + pan.x).toBeCloseTo(VIEWPORT_WIDTH_PX / 2, 0)
    expect(parseFloat(node.style.top) + parseFloat(node.style.height) / 2 + pan.y)
      .toBeCloseTo((VIEWPORT_HEIGHT_PX + REVIEW_CANVAS_FOCUS_INSETS.top - REVIEW_CANVAS_FOCUS_INSETS.bottom) / 2, 0)
    expect(lastAnchor(wrapper)?.filePath).toBe(population.sections[1]?.changedLineRanges[0]?.filePath)
  })

  it('names every fitted tile and reveals wrapped summaries when zoomed in', async () => {
    const files = Array.from({ length: 240 }, (_, index) => {
      const file = largeFile(index)
      return { ...file, ranking: { ...file.ranking, orderRank: index } }
    })
    const plan = {
      ...largeAnalysis(), files,
      stacks: [reviewStack({ id: 'all', title: 'All', explanation: 'Overview.', fileIds: files.map((file) => file.id) })],
    }
    expect(files.length).toBeGreaterThan(0)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    api(wrapper).zoomToFit()
    await nextTick()
    const tiles = wrapper.findAll('.review-canvas-tile')
    expect(tiles.length).toBeGreaterThan(0)
    for (const tile of tiles) {
      expect(tile.get('.review-canvas-tile-name').text()).toBeTruthy()
      expect(tile.text()).not.toMatch(/^\d+$/)
      const zoom = stageZoom(wrapper)
      const label = tile.get('.review-canvas-tile-copy').element as HTMLElement
      expect(parseFloat(label.style.fontSize) * zoom).toBeCloseTo(REVIEW_CANVAS_TILE_FONT_PX)
    }
    const maxZoomSteps = 30
    for (let step = 0; step < maxZoomSteps && stageZoom(wrapper) < 0.4; step += 1) {
      api(wrapper).zoomIn()
      await nextTick()
    }
    const summaries = wrapper.findAll('.review-canvas-tile-summary')
    expect(summaries.length).toBeGreaterThan(0)
    expect(summaries.every(summary => summary.text().length > 0)).toBe(true)
    const directories = wrapper.findAll('.review-canvas-tile-directory')
    expect(directories.length).toBeGreaterThan(0)
    expect(directories.every(directory => directory.text().startsWith('src/'))).toBe(true)
  })

  it('keeps a 224-card first stack readable after fit and zoom out', async () => {
    const files = Array.from({ length: FIRST_STACK_CARD_COUNT }, (_, index) => {
      const file = largeFile(index)
      return { ...file, ranking: { ...file.ranking, orderRank: index } }
    })
    const plan = {
      ...largeAnalysis(), files,
      stacks: [reviewStack({ id: 'all', title: 'All', explanation: 'Overview.', fileIds: files.map(file => file.id) })],
    }
    expect(files).toHaveLength(FIRST_STACK_CARD_COUNT)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: plan, density: '10x' } })
    await nextTick()
    api(wrapper).zoomToFit()
    await nextTick()
    expect(stageZoom(wrapper)).toBe(REVIEW_CANVAS_MIN_READABLE_ZOOM)
    const stage = wrapper.get('.review-canvas-stage').element as HTMLElement
    expect(parseFloat(stage.style.width) * stageZoom(wrapper)).toBeGreaterThan(VIEWPORT_WIDTH_PX)
    expect(wrapper.findAll('.review-canvas-tile-name').length).toBeGreaterThan(0)
    expect(wrapper.get('[data-review-canvas-node="section:file-0:section-0"] .review-canvas-tile-name').text()).toBe('module-0.ts')
    api(wrapper).zoomOut()
    await nextTick()
    expect(stageZoom(wrapper)).toBe(REVIEW_CANVAS_MIN_READABLE_ZOOM)
  })

  it('steps across stacks on the all-stack canvas without resetting global position', async () => {
    const plan = analysis()
    const stacks = [
      reviewStack({ id: 'runtime-only', title: 'Runtime', explanation: 'Runtime first.', fileIds: ['runtime'] }),
      reviewStack({ id: 'docs-only', title: 'Docs', explanation: 'Guide next.', fileIds: ['docs'] }),
      reviewStack({ id: 'bundle-only', title: 'Bundle', explanation: 'Output last.', fileIds: ['bundle'] }),
    ]
    const wrapper = mount(GcReviewConstellation, { props: { analysis: { ...plan, stacks }, density: '10x' } })
    api(wrapper).nextFile()
    await nextTick()
    expect(wrapper.get('[aria-current="step"]').attributes('data-review-canvas-card')).toBe('guide')
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(3, 4))
    expect(announcement(wrapper)).toBe(REVIEW_CONSTELLATION_COPY.movedTo('Guide', 3, 4))
  })

  it('starts at the first tree step when the next stack replaces a nonzero step index', async () => {
    const plan = analysis()
    const stacks = [
      reviewStack({ id: 'runtime-only', title: 'Runtime', explanation: 'Runtime first.', fileIds: ['runtime'] }),
      reviewStack({ id: 'support', title: 'Support', explanation: 'Guide then bundle.', fileIds: ['docs', 'bundle'] }),
    ]
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: { ...plan, stacks }, density: '10x', selectedStackId: 'runtime-only' },
    })
    expect(wrapper.findAll('[data-review-canvas-card]')).toHaveLength(2)
    await card(wrapper, 'handler').get('.review-canvas-step-next').trigger('click')
    await card(wrapper, 'validation').get('.review-canvas-step-next').trigger('click')
    expect(wrapper.emitted('selectStack')?.[0]).toEqual([stacks[1]])
    await wrapper.setProps({ selectedStackId: 'support' })
    await nextTick()
    expect(wrapper.findAll('[data-review-canvas-card]')).toHaveLength(2)
    expect(wrapper.get('[data-review-canvas-node="section:docs:guide"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(1, 2))
  })

  it('keeps an uncached stack placeholder free of inline loading indicators', async () => {
    const plan = analysis()
    const stackId = 'pending-stack'
    const wrapper = mount(GcReviewConstellation, {
      props: {
        analysis: { ...plan, stacks: [], files: [], fileTree: [] },
        density: '1x',
        selectedStackId: stackId,
        pageWaiting: { 0: true },
        manifest: {
          schemaVersion: plan.schemaVersion, generation: 'test-generation', scope: plan.scope,
          intent: plan.intent, summary: plan.summary, confidence: plan.confidence,
          orderRuleVersion: plan.orderRuleVersion, orderRuleDigest: plan.orderRuleDigest,
          relationsTruncated: plan.relationsTruncated,
          stackIds: [stackId], fileIds: [], fileTreeStackIds: [stackId],
        },
        pageErrors: { 0: 'Stack page unavailable.' },
        pageLoading: { 0: false },
        pageRecoveries: { 0: 'retry' },
      },
    })
    expect(wrapper.find('.review-constellation-empty').exists()).toBe(true)
    expect(wrapper.findAll('.review-constellation-empty button')).toHaveLength(0)
    const failedRow = wrapper.get(`[data-review-stack="${stackId}"]`)
    expect(failedRow.attributes('disabled')).toBeDefined()
    expect(failedRow.attributes('aria-label')).not.toBe(REVIEW_CONSTELLATION_COPY.pageLoad)
    await failedRow.trigger('click')
    expect(wrapper.emitted('requestOrdinal')).toBeUndefined()
    expect(wrapper.text()).not.toContain('Stack page unavailable.')
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
    expect(wrapper.find('[data-ui="review-constellation.page-progress"]').exists()).toBe(false)
    expect(wrapper.find('.review-constellation-empty button').exists()).toBe(false)
    expect(wrapper.text()).not.toMatch(/Loading/i)
    expect(wrapper.text()).not.toContain(REVIEW_CONSTELLATION_COPY.pageRetry)
    expect(wrapper.find('.review-stack-counts[role="status"]').exists()).toBe(false)
    await wrapper.setProps({ pageRecoveries: { 0: 'reanalyze' } })
    expect(wrapper.get(`[data-review-stack="${stackId}"]`).attributes('disabled')).toBeDefined()
    expect(wrapper.findAll('.review-constellation-empty button')).toHaveLength(0)
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.reanalyze)
    await wrapper.setProps({ analysis: { ...plan, stacks: [reviewStack({ id: stackId, title: 'Pending', explanation: '', fileIds: plan.files.map(file => file.id) })] } })
    expect(wrapper.find('.review-constellation-empty').exists()).toBe(false)
  })

  it('aligns rendered pan offsets to device pixels at native scale', async () => {
    vi.stubGlobal('devicePixelRatio', 2)
    const wrapper = canvas()
    await nextTick()
    const element = canvasElement(wrapper)
    element.dispatchEvent(new WheelEvent('wheel', { deltaX: 0.27, deltaY: 0.38, bubbles: true, cancelable: true }))
    await nextTick()
    const position = stageTranslate(wrapper)
    expect(Number.isInteger(position.x * window.devicePixelRatio)).toBe(true)
    expect(Number.isInteger(position.y * window.devicePixelRatio)).toBe(true)
    expect(stageTransform(wrapper)).not.toContain('translate3d')
    expect(stageZoom(wrapper)).toBe(1)
  })

  it('clips the shared canvas while keeping its toolbar and pager outside the transformed stage', () => {
    const hostSource = readFileSync(resolve('src/components/organisms/GcCanvasHost.vue'), 'utf8')
    const hostStyles = parse(/<style scoped>([\s\S]*?)<\/style>/.exec(hostSource)?.[1] ?? '')
    const hostRules: string[] = []
    hostStyles.walkRules('.canvas-host', rule => {
      rule.walkDecls('overflow', declaration => { hostRules.push(declaration.value) })
    })
    expect(hostRules.length).toBeGreaterThan(0)
    expect(hostRules).toContain('clip')
    expect(constellationDeclarations('.review-canvas')).toMatchObject({ overflow: 'clip' })
    const wrapper = canvas()
    const stage = wrapper.get('.review-canvas-stage')
    const overlay = wrapper.get('.review-canvas-overlay')
    expect(stage.element.parentElement).toBe(overlay.element.parentElement)
    expect(stageTransform(wrapper)).toContain('scale(')
    expect(overlay.attributes('style')).toBeUndefined()
  })

  it('centers next-step and rail-file focus inside the canvas controls', async () => {
    const wrapper = canvas()
    const nodes = wrapper.findAll('[data-review-canvas-node]')
    expect(nodes.length).toBeGreaterThan(1)
    api(wrapper).nextStep()
    await nextTick()
    await nextTick()
    expectFocusedCardVisible(wrapper)
    await wrapper.setProps({ selectedStackId: 'request-path' })
    await wrapper.get('[data-review-file="docs"]').trigger('click')
    await nextTick()
    await nextTick()
    expect(wrapper.get('[data-review-canvas-node="section:docs:guide"]').attributes('aria-selected')).toBe('true')
    expectFocusedCardVisible(wrapper)
  })

  it('keeps an expanded card fully visible and the toolbar fixed', async () => {
    const wrapper = canvas()
    const toolbar = wrapper.get('.review-canvas-toolbar')
    const before = toolbar.attributes('style')
    const cards = wrapper.findAll('[data-review-canvas-card]')
    expect(cards.length).toBeGreaterThan(0)
    await card(wrapper, 'handler').get('.review-canvas-expand').trigger('click')
    await nextTick()
    expect(wrapper.get('[data-review-canvas-node="section:runtime:handler"]').classes()).toContain('expanded')
    expectFocusedCardVisible(wrapper)
    expect(toolbar.attributes('style')).toBe(before)
    expect(toolbar.element.closest('.review-canvas-stage')).toBeNull()
  })

  it('shows the selected stack title and scoped card counts in Skim', async () => {
    const plan = analysis()
    const stacks = [
      reviewStack({ id: 'runtime-only', title: 'Runtime', explanation: 'Runtime first.', fileIds: ['runtime'] }),
      reviewStack({ id: 'docs-only', title: 'Docs', explanation: 'Only the guide.', fileIds: ['docs'] }),
      reviewStack({ id: 'bundle-only', title: 'Bundle', explanation: 'Generated output.', fileIds: ['bundle'] }),
    ]
    expect(stacks.length).toBeGreaterThan(0)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: { ...plan, stacks }, density: '0.1x', selectedStackId: 'docs-only' } })
    await nextTick()
    expect(wrapper.get('.review-canvas-toolbar').text()).toContain('Docs')
    expect(wrapper.get('[data-review-stack="docs-only"]').attributes('aria-current')).toBe('true')
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(1, 1))
    expect(wrapper.get('.review-density-count').text()).toContain('1 shown · 0 folded')
  })

  it.each(['1x', '10x'] as const)('shows every stack at %s detail', async density => {
    const plan = analysis()
    const stacks = [
      reviewStack({ id: 'runtime-only', title: 'Runtime', explanation: 'Runtime first.', fileIds: ['runtime'] }),
      reviewStack({ id: 'docs-only', title: 'Docs', explanation: 'Only the guide.', fileIds: ['docs'] }),
      reviewStack({ id: 'bundle-only', title: 'Bundle', explanation: 'Generated output.', fileIds: ['bundle'] }),
    ]
    expect(stacks.length).toBeGreaterThan(0)
    const wrapper = mount(GcReviewConstellation, { props: { analysis: { ...plan, stacks }, density, selectedStackId: 'runtime-only' } })
    const scoped = wrapper.findAll('[data-review-canvas-node]')
    expect(scoped.length).toBeGreaterThan(0)
    await wrapper.setProps({ selectedStackId: null })
    const all = wrapper.findAll('[data-review-canvas-node]')
    expect(all.length).toBeGreaterThan(scoped.length)
    expect(wrapper.get('.review-canvas-toolbar').text()).toContain(REVIEW_CONSTELLATION_DESIGN_COPY.wholeReview)
    expect(wrapper.findAll('[data-review-stack]')).toHaveLength(stacks.length)
  })

  it('offers a readable expand control on every compact section tile', async () => {
    const wrapper = canvas('1x')
    for (let step = 0; step < 3; step += 1) api(wrapper).zoomOut()
    await nextTick()
    const sections = wrapper.findAll('[data-review-canvas-node^="section:"]')
    expect(sections.length).toBeGreaterThan(0)
    const controls = sections.map(section => section.find('.review-canvas-tile-expand'))
    expect(controls.every(control => control.exists())).toBe(true)
    await controls[0]?.trigger('click')
    await nextTick()
    expect(wrapper.find('[data-review-canvas-node].expanded [data-review-canvas-card]').exists()).toBe(true)
  })
})
