import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import type { ReviewAnalysis, ReviewDensity, ReviewNodeId } from '@/types/generated/bindings'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)
const densityCases = [
  ['0.1x', '0.1x'], ['0.1x', '1x'], ['0.1x', '10x'],
  ['1x', '0.1x'], ['1x', '1x'], ['1x', '10x'],
  ['10x', '0.1x'], ['10x', '1x'], ['10x', '10x'],
] as const satisfies readonly (readonly [ReviewDensity, ReviewDensity])[]

function analysis(): ReviewAnalysis {
  return {
    schemaVersion: 'pr-review-analysis/v1',
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pull-request-1', baseOid, headOid },
    intent: 'Confirm the request path before its asset update.',
    summary: 'Start with the request path, then verify the binary asset has no line evidence.',
    confidence: 0.9,
    stacks: [{ id: 'request-path', title: 'Request path', explanation: 'The runtime path establishes the expected behavior.', fileIds: ['runtime', 'asset'] }],
    files: [
      { id: 'runtime', path: 'src/request.ts', previousPath: null, reviewPriority: 'primary', changeKind: 'runtime', explanation: 'The request flow changes here.', lineCoverage: { kind: 'complete' }, sectionTree: { sections: [{ id: 'handler', title: 'Request handler', reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Check the changed validation branch.', changedLineRanges: [{ filePath: 'src/request.ts', side: 'new', lineStart: 14, lineEnd: 16, baseOid, headOid, contextHash: digest, targetHash: digest }] }, { id: 'validation', title: 'Validation', reviewPriority: 'secondary', changeKind: 'runtime', explanation: 'Check the validation outcome.', changedLineRanges: [{ filePath: 'src/request.ts', side: 'new', lineStart: 21, lineEnd: 21, baseOid, headOid, contextHash: digest, targetHash: digest }] }], branches: [{ parentId: 'handler', childId: 'validation', order: 0, explanation: 'Review validation after the request handler.' }] } },
      { id: 'asset', path: 'assets/logo.png', previousPath: null, reviewPriority: 'skim', changeKind: 'generated', explanation: 'The file is binary.', lineCoverage: { kind: 'unavailable', reason: 'providerOmitted' }, sectionTree: null },
    ],
    fileTree: [{ stackId: 'request-path', tree: { branches: [{ parentId: 'runtime', childId: 'asset', order: 0, explanation: 'Inspect the asset after the request path.' }] } }],
  }
}

function noTextualChangesAnalysis(): ReviewAnalysis {
  const current = analysis()
  return {
    ...current,
    files: current.files.map((file) => file.id === 'asset'
      ? { ...file, lineCoverage: { kind: 'noTextualChanges', reason: 'renameOnly' }, sectionTree: null }
      : file),
  }
}

function panel(density: ReviewDensity = '1x', expandedNodes: readonly ReviewNodeId[] = []) {
  return mount(GcReviewAnalysisPanel, { props: { analysis: analysis(), density, expandedNodes } })
}

describe('GcReviewAnalysisPanel', () => {
  it.each(densityCases)('uses the frozen density request for %s to %s', async (current, selected) => {
    const wrapper = panel(current)
    await wrapper.get(`[data-review-density="${selected}"]`).trigger('click')
    if (current === selected) expect(wrapper.emitted('setDensity')).toBeUndefined()
    else expect(wrapper.emitted('setDensity')?.[0]).toEqual([{ providerAccountId: 'account-1', density: selected }])
  })

  it('selects a stack', async () => {
    const wrapper = panel()
    await wrapper.get('[data-review-stack="request-path"]').trigger('click')
    expect(wrapper.emitted('selectStack')?.[0]?.[0]).toEqual(analysis().stacks[0])
  })

  it('emits exact expansion and anchor DTOs without offering anchors for unavailable evidence', async () => {
    const wrapper = panel('1x', [{ kind: 'file', fileId: 'runtime' }, { kind: 'section', fileId: 'runtime', sectionId: 'handler' }])
    expect(wrapper.get('[data-review-analysis-file="assets/logo.png"]').attributes('style')).toContain('margin-left: 12px')
    expect(wrapper.get('[data-review-file-transition="asset"]').text()).toBe('Inspect the asset after the request path.')
    expect(wrapper.get('[data-review-section-transition="validation"]').text()).toBe('Review validation after the request handler.')
    expect(wrapper.text().indexOf('Inspect the asset after the request path.')).toBeLessThan(wrapper.text().indexOf('assets/logo.png'))
    expect(wrapper.text().indexOf('Review validation after the request handler.')).toBeLessThan(wrapper.text().indexOf('Validation'))
    await wrapper.get('[aria-label="Go to lines 14 through 16"]').trigger('click')
    expect(wrapper.emitted('selectAnchor')?.[0]?.[0]).toEqual(analysis().files[0]?.sectionTree?.sections[0]?.changedLineRanges[0])
    await wrapper.get('[aria-label="Collapse src/request.ts"]').trigger('click')
    expect(wrapper.emitted('setNodeExpanded')?.[0]?.[0]).toEqual({ scope: analysis().scope, nodeId: { kind: 'file', fileId: 'runtime' }, expanded: false })
    await wrapper.get('[aria-label="Collapse Request handler"]').trigger('click')
    expect(wrapper.emitted('setNodeExpanded')?.[1]?.[0]).toEqual({ scope: analysis().scope, nodeId: { kind: 'section', fileId: 'runtime', sectionId: 'handler' }, expanded: false })
    expect(wrapper.get('[data-review-analysis-file="assets/logo.png"]').text()).toContain('Line evidence is unavailable for this file.')
    expect(wrapper.find('[data-review-analysis-file="assets/logo.png"] [aria-label^="Go to line"]').exists()).toBe(false)
  })

  it('states no-textual-change evidence without a section tree or anchor controls', () => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: { analysis: noTextualChangesAnalysis(), density: '1x' } })
    const asset = wrapper.get('[data-review-analysis-file="assets/logo.png"]')
    expect(asset.text()).toContain('This file has no textual changes to inspect. This change only renames the file.')
    expect(asset.find('[aria-label^="Go to line"]').exists()).toBe(false)
    expect(asset.find('.review-analysis-sections').exists()).toBe(false)
  })

  it('makes no plan and failed plan states explicit', async () => {
    const empty = mount(GcReviewAnalysisPanel, { props: { analysis: null, density: '1x' } })
    expect(empty.text()).toContain('No review plan yet')
    const unavailable = mount(GcReviewAnalysisPanel, { props: { analysis: null, density: '1x', error: 'The saved analysis is stale.' } })
    expect(unavailable.get('[role="alert"]').text()).toBe('The saved analysis is stale.')
  })
})
