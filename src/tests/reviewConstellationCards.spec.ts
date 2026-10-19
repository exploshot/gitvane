import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { parse } from 'postcss'
import { beforeEach, describe, expect, it } from 'vitest'

import GcReviewCanvasCard from '@/components/organisms/GcReviewCanvasCard.vue'
import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import { REVIEW_CANVAS_CARD_PREVIEW_LINES } from '@/constants/reviewCanvas'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { reviewSection } from '@/tests/support/reviewAnalysisFixtures'
import type { DiffFile } from '@/types/generated/bindings'

const section = reviewSection({
  id: 'request', title: 'Validate requests', reviewPriority: 'primary', changeKind: 'runtime',
  explanation: 'Reject invalid request payloads', changedLineRanges: [],
})
const props = { section, fileId: 'request-file', path: 'src/request.ts', stepNumber: 4 }
const lineCount = REVIEW_CANVAS_CARD_PREVIEW_LINES + 2
const diff: DiffFile = {
  context: null, contextUnavailableReason: null, oldPath: props.path, newPath: props.path,
  status: 'modified', binary: false,
  hunks: [{
    selection: null, header: '@@ -0,0 +1,8 @@', oldStart: 0, oldLines: 0, newStart: 1, newLines: lineCount,
    lines: Array.from({ length: lineCount }, (_, index) => ({
      origin: 'addition', oldLineno: null, newLineno: index + 1,
      content: `validate(${index})`, rawContent: [],
    })),
  }],
}

beforeEach(() => setActivePinia(createPinia()))

describe('constellation card density', () => {
  it('shows the global review step and preserves its allocated box through loading', async () => {
    const wrapper = mount(GcReviewCanvasCard, { props: { ...props, density: '10x', diffLoading: true } })
    expect(wrapper.get('.review-canvas-step-number').text()).toBe('4')
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.find('.review-canvas-preview-pending').exists()).toBe(false)
    expect(wrapper.find('.review-canvas-preview .diff-viewport').exists()).toBe(false)
    const source = readFileSync(resolve('src/components/organisms/GcReviewCanvasCard.vue'), 'utf8')
    const css = /<style scoped>([\s\S]*?)<\/style>/.exec(source)?.[1]
    if (css === undefined) throw new Error('Missing card styles')
    const declarations: Record<string, string> = {}
    parse(css).walkRules('.review-canvas-card', (rule) => {
      rule.walkDecls((declaration) => { declarations[declaration.prop] = declaration.value })
    })
    expect(declarations.width).toBe('100%')
    expect(declarations.height).toBe('100%')
    expect(declarations['grid-template-rows']).toBe('auto')
    const previewRows: string[] = []
    parse(css).walkRules(rule => {
      if (!rule.selector.split(',').some(selector => selector.trim() === '.review-canvas-card.has-preview')) return
      rule.walkDecls('grid-template-rows', declaration => { previewRows.push(declaration.value) })
    })
    expect(previewRows).toEqual(['auto minmax(0, 1fr)'])
    expect(wrapper.classes()).toContain('has-preview')
    await wrapper.setProps({ diffLoading: false })
    expect(wrapper.classes()).toContain('has-preview')
    expect(wrapper.find('.review-canvas-preview-pending').exists()).toBe(false)
    expect(wrapper.find('.review-canvas-preview .diff-viewport').exists()).toBe(false)
    await wrapper.setProps({ diffLoading: false, diff })
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.findAll('.diff-line-body')).toHaveLength(lineCount)
    expect(wrapper.classes()).toContain('has-preview')
    expect(wrapper.get('.review-canvas-step-number').text()).toBe('4')
    await wrapper.setProps({ diff: null, diffError: 'Diff request failed' })
    expect(wrapper.classes()).not.toContain('has-preview')
    expect(wrapper.find('.review-canvas-preview').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Diff request failed')
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
  })

  it('shows all available section lines at Everything and no diff at Skim', async () => {
    const wrapper = mount(GcReviewCanvasCard, { props: { ...props, density: '10x', diff } })
    expect(wrapper.findAll('.diff-line-body')).toHaveLength(lineCount)
    await wrapper.setProps({ density: '0.1x' })
    expect(wrapper.find('.review-canvas-preview').exists()).toBe(false)
    expect(wrapper.get('.review-canvas-step-number').text()).toBe('4')
  })

  it('keeps errors visible without an endless skeleton and preserves the expanded slot', async () => {
    const wrapper = mount(GcReviewCanvasCard, {
      props: { ...props, density: '10x', diffError: 'Diff request failed' }, slots: { expanded: 'Interactive review diff' },
    })
    expect(wrapper.find('.review-canvas-preview').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Diff request failed')
    expect(wrapper.find('.gc-skeleton').exists()).toBe(false)
    await wrapper.setProps({ expanded: true })
    expect(wrapper.find('.review-canvas-preview').exists()).toBe(false)
    expect(wrapper.get('.review-canvas-expanded').text()).toBe('Interactive review diff')
  })

  it('labels an older read as needing re-check when content comparison is unavailable', () => {
    const marks = useReviewMarksStore()
    marks.marks.olderHead = [{ headOid: 'a'.repeat(40),
      nodeId: { kind: 'section', fileId: props.fileId, sectionId: section.id }, contentAnchor: null }]
    const wrapper = mount(GcReviewCanvasCard, { props })
    expect(wrapper.get('.review-canvas-older-head').text()).toBe('Needs re-check · reviewed at an older head')
    expect(wrapper.get('.review-canvas-reviewed').attributes('aria-pressed')).toBe('false')
    wrapper.unmount()
  })

  it('labels a parent fold with its aggregate section count', async () => {
    const group = {
      id: 'fold-parent', parentId: 'parent', reviewPriority: 'skim' as const, changeKind: 'docs' as const,
      nodeIds: [{ kind: 'section' as const, fileId: 'request-file', sectionId: 'child' }],
      branchCount: 1, sectionCount: 3, changedLineCount: 12,
    }
    const wrapper = mount(GcReviewFoldCard, { props: { group } })
    expect(wrapper.get('[data-count-badge]').text()).toBe('3 folded')
    expect(wrapper.attributes('aria-label')).toBe('Unfold 3 sections')
    await wrapper.trigger('click')
    expect(wrapper.emitted('unfold')).toEqual([[group]])
  })
})
