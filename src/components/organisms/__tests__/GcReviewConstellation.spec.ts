import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import { useReviewDensity } from '@/composables/useReviewDensity'
import { REVIEW_ANALYSIS_COPY, REVIEW_CONSTELLATION_COPY, REVIEW_RECOVERY_COPY } from '@/constants/reviewAnalysis'
import type { ReviewAnalysis, ReviewDensity, ReviewNodeId } from '@/types/generated/bindings'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)

function range(filePath: string, lineStart: number, lineEnd: number) {
  return { filePath, side: 'new' as const, lineStart, lineEnd, baseOid, headOid, contextHash: digest, targetHash: digest }
}

function analysis(): ReviewAnalysis {
  return {
    schemaVersion: 'pr-review-analysis/v1',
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
            { id: 'handler', title: 'Request handler', reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Check the changed validation branch.', changedLineRanges: [range('src/request.ts', 14, 16)] },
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
  }
}

function canvas(density: ReviewDensity = '10x', expandedNodes: readonly ReviewNodeId[] = []) {
  return mount(GcReviewConstellation, { props: { analysis: analysis(), density, expandedNodes } })
}

function visible(density: ReviewDensity) {
  const plan = analysis()
  const view = useReviewDensity(() => plan, () => density, () => [])
  const sections = [...view.visibleSections.value.values()].flat()
  return { files: view.visibleFiles.value, sections, foldGroups: view.foldGroups.value }
}

const sectionOf = (id: string) => analysis().files.flatMap((file) => file.sectionTree?.sections ?? []).find((section) => section.id === id)

describe('GcReviewConstellation', () => {
  it('draws one card per visible section and one arrowed edge per parented node', () => {
    const expected = visible('10x')
    expect(expected.files.length).toBeGreaterThan(1)
    expect(expected.sections.length).toBeGreaterThan(expected.files.length)
    const wrapper = canvas()
    const cards = wrapper.findAll('[data-review-canvas-card]')
    expect(cards).toHaveLength(expected.sections.length)
    expect(wrapper.findAll('[data-review-canvas-file]')).toHaveLength(expected.files.length)
    const nodes = wrapper.findAll('[data-review-canvas-node]')
    const edges = wrapper.findAll('.review-constellation-edge')
    expect(nodes.length).toBe(expected.files.length + expected.sections.length)
    expect(edges).toHaveLength(expected.sections.length)
    expect(edges.every((edge) => edge.attributes('marker-end') === 'url(#review-constellation-arrow)')).toBe(true)
    expect(wrapper.findAll('#review-constellation-arrow')).toHaveLength(1)
  })

  it('shows the file path and its tree or source choice on every root node', () => {
    const wrapper = canvas()
    const root = wrapper.get('[data-review-canvas-file="runtime"]')
    expect(root.text()).toContain('src/request.ts')
    const toggle = root.get(`[aria-label="${REVIEW_CONSTELLATION_COPY.viewToggle('src/request.ts')}"]`)
    const buttons = toggle.findAll('button')
    expect(buttons).toHaveLength(2)
    expect(buttons[0]?.attributes('aria-pressed')).toBe('true')
    expect(buttons[1]?.attributes('aria-pressed')).toBe('false')
  })

  it('opens the exact diff when a file asks for its source', async () => {
    const wrapper = canvas()
    const root = wrapper.get('[data-review-canvas-file="runtime"]')
    const source = root.findAll('button').find((button) => button.text() === REVIEW_CONSTELLATION_COPY.sourceView)
    expect(source).toBeDefined()
    await source?.trigger('click')
    expect(wrapper.emitted('selectAnchor')?.[0]?.[0]).toEqual(sectionOf('handler')?.changedLineRanges[0])
    expect(wrapper.get('[data-review-canvas-file="runtime"]').findAll('button')[1]?.attributes('aria-pressed')).toBe('true')
  })

  it('counts the steps and starts on the first one', () => {
    const expected = visible('10x')
    const wrapper = canvas()
    expect(wrapper.get('.review-constellation-step').text())
      .toBe(REVIEW_CONSTELLATION_COPY.stepCounter(1, expected.sections.length))
    expect(wrapper.findAll('[aria-current="step"]')).toHaveLength(1)
  })

  it('disables both backward controls on the first step and explains why', () => {
    const wrapper = canvas()
    const previousStep = wrapper.get('[data-review-constellation-control="previous-step"]')
    const previousFile = wrapper.get('[data-review-constellation-control="previous-file"]')
    expect(previousStep.attributes('disabled')).toBeDefined()
    expect(previousStep.attributes('title')).toBe(REVIEW_CONSTELLATION_COPY.atFirstStep)
    expect(previousFile.attributes('disabled')).toBeDefined()
    expect(previousFile.attributes('title')).toBe(REVIEW_CONSTELLATION_COPY.atFirstFile)
    expect(wrapper.get('[data-review-constellation-control="next-step"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-review-constellation-control="next-step"]').attributes('title'))
      .toBe(REVIEW_CONSTELLATION_COPY.nextStep)
  })

  it('steps forward, opens the diff and announces the move politely', async () => {
    const total = visible('10x').sections.length
    const wrapper = canvas()
    await wrapper.get('[data-review-constellation-control="next-step"]').trigger('click')
    expect(wrapper.emitted('selectAnchor')?.[0]?.[0]).toEqual(sectionOf('validation')?.changedLineRanges[0])
    expect(wrapper.get('.review-constellation-step').text()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(2, total))
    expect(wrapper.get('[aria-live="polite"]').text())
      .toBe(REVIEW_CONSTELLATION_COPY.movedTo('Validation', 2, total))
  })

  it('jumps file by file and reports itself at the last one', async () => {
    const expected = visible('10x')
    const total = expected.sections.length
    const filesWithSteps = expected.files.filter((file) => (file.sectionTree?.sections.length ?? 0) > 0)
    expect(filesWithSteps.length).toBeGreaterThan(2)
    const wrapper = canvas()
    await wrapper.get('[data-review-constellation-control="next-file"]').trigger('click')
    expect(wrapper.emitted('selectAnchor')?.[0]?.[0]).toEqual(sectionOf('guide')?.changedLineRanges[0])
    expect(wrapper.get('[aria-live="polite"]').text())
      .toBe(REVIEW_CONSTELLATION_COPY.movedTo('Guide', 3, total))
    expect(wrapper.get('[data-review-constellation-control="next-file"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-review-constellation-control="next-file"]').trigger('click')
    expect(wrapper.get('[aria-live="polite"]').text())
      .toBe(REVIEW_CONSTELLATION_COPY.movedTo('Output', total, total))
    const nextFile = wrapper.get('[data-review-constellation-control="next-file"]')
    expect(nextFile.attributes('disabled')).toBeDefined()
    expect(nextFile.attributes('title')).toBe(REVIEW_CONSTELLATION_COPY.atLastFile)
    const previousFile = wrapper.get('[data-review-constellation-control="previous-file"]')
    expect(previousFile.attributes('disabled')).toBeUndefined()
    await previousFile.trigger('click')
    expect(wrapper.get('[aria-live="polite"]').text())
      .toBe(REVIEW_CONSTELLATION_COPY.movedTo('Guide', 3, total))
  })

  it('activates the card the reviewer clicks', async () => {
    const wrapper = canvas()
    await wrapper.get('[data-review-canvas-card="guide"]').trigger('click')
    expect(wrapper.emitted('selectAnchor')?.[0]?.[0]).toEqual(sectionOf('guide')?.changedLineRanges[0])
    expect(wrapper.get('[aria-current="step"]').attributes('data-review-canvas-card')).toBe('guide')
  })

  it('unfolds every node behind a fold card', async () => {
    const folded = visible('1x')
    expect(folded.foldGroups.length).toBeGreaterThan(0)
    const group = folded.foldGroups[0]
    expect(group).toBeDefined()
    if (group === undefined) return
    const wrapper = canvas('1x')
    const card = wrapper.get(`[data-review-fold="${group.id}"]`)
    expect(card.text()).toContain(REVIEW_ANALYSIS_COPY.foldSummary(group.branchCount, group.sectionCount, group.changedLineCount))
    await card.trigger('click')
    expect(wrapper.emitted('setNodeExpanded')).toEqual(group.nodeIds.map((nodeId) => [
      { scope: analysis().scope, nodeId, expanded: true },
    ]))
  })

  it('changes density through the frozen request', async () => {
    const wrapper = canvas()
    const balanced = wrapper.findAll(`[aria-label="${REVIEW_ANALYSIS_COPY.density}"] button`)
      .find((button) => button.text() === '1×')
    expect(balanced).toBeDefined()
    await balanced?.trigger('click')
    expect(wrapper.emitted('setDensity')?.[0]).toEqual([{ providerAccountId: 'account-1', density: '1x' }])
  })

  it('keeps only the selected stack files on the canvas', () => {
    const plan = analysis()
    const scoped = mount(GcReviewConstellation, {
      props: {
        analysis: { ...plan, stacks: [{ id: 'docs-only', title: 'Docs', explanation: 'Only the guide.', fileIds: ['docs'] }, ...plan.stacks] },
        density: '10x',
        selectedStackId: 'docs-only',
      },
    })
    const files = scoped.findAll('[data-review-canvas-file]')
    expect(files).toHaveLength(1)
    expect(files[0]?.attributes('data-review-canvas-file')).toBe('docs')
  })

  it('states the empty, busy and failed canvases', () => {
    const empty = mount(GcReviewConstellation, { props: { analysis: null, density: '1x' } })
    expect(empty.get('.review-constellation-empty').text()).toContain(REVIEW_ANALYSIS_COPY.noPlanBody)
    expect(empty.find('.review-constellation-stage').exists()).toBe(false)
    const busy = mount(GcReviewConstellation, { props: { analysis: null, density: '1x', analyzing: true } })
    expect(busy.get('[role="status"]').find('.gc-skeleton').exists()).toBe(true)
    const failed = mount(GcReviewConstellation, { props: { analysis: null, density: '1x', error: 'The saved analysis is stale.' } })
    expect(failed.get('.review-constellation-error-message').text()).toBe('The saved analysis is stale.')
  })

  it('gives the empty state a primary action that analyzes the pull request', async () => {
    const wrapper = mount(GcReviewConstellation, { props: { analysis: null, density: '1x' } })
    const action = wrapper.get('.review-constellation-empty button')
    expect(action.text()).toBe(REVIEW_ANALYSIS_COPY.analyze)
    await action.trigger('click')
    expect(wrapper.emitted('analyze')).toHaveLength(1)
  })

  it('gives the error banner a retry action that re-runs the analysis', async () => {
    const wrapper = mount(GcReviewConstellation, { props: { analysis: null, density: '1x', error: 'The saved analysis is stale.' } })
    expect(wrapper.findAll('.review-constellation-empty button')).toHaveLength(0)
    const action = wrapper.get('.review-constellation-error button')
    expect(action.text()).toBe(REVIEW_ANALYSIS_COPY.retry)
    await action.trigger('click')
    expect(wrapper.emitted('analyze')).toHaveLength(1)
    expect(wrapper.emitted('recover')).toBeUndefined()
  })

  it('offers sync-and-retry instead of retry once the store flags the plan as recoverable', async () => {
    const wrapper = mount(GcReviewConstellation, {
      props: { analysis: null, density: '1x', error: 'The saved analysis is stale.', canRecover: true },
    })
    const action = wrapper.get('.review-constellation-error button')
    expect(action.text()).toBe(REVIEW_RECOVERY_COPY.syncAndRetry)
    await action.trigger('click')
    expect(wrapper.emitted('recover')).toHaveLength(1)
    expect(wrapper.emitted('analyze')).toBeUndefined()
    await wrapper.setProps({ recovering: true })
    expect(wrapper.get('.review-constellation-error button').text()).toBe(REVIEW_RECOVERY_COPY.syncing)
    expect(wrapper.get('.review-constellation-error button').attributes('disabled')).toBeDefined()
  })
})
