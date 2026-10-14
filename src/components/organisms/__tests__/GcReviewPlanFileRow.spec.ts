import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'
import GcReviewPlanFileRow from '@/components/organisms/GcReviewPlanFileRow.vue'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { reviewFile } from '@/tests/support/reviewAnalysisFixtures'

const path = 'crates/providers/src/github_adapter.rs'
const baseOid = 'a'.repeat(40)
const headOid = 'b'.repeat(40)
const digest = 'd'.repeat(64)
const rangeScope = { filePath: path, baseOid, headOid, contextHash: digest, targetHash: digest }
const file = reviewFile({
  id: 'entry',
  path,
  previousPath: 'crates/providers/src/adapter.rs',
  reviewPriority: 'primary',
  changeKind: 'runtime',
  explanation: 'Review the adapter.',
  lineCoverage: { kind: 'complete' },
  sectionTree: { branches: [], sections: [{
    id: 'section', title: 'Adapter', explanation: 'Review the adapter.',
    reviewPriority: 'primary', changeKind: 'runtime',
    changedLineRanges: [
      { ...rangeScope, side: 'new', lineStart: 10, lineEnd: 12 },
      { ...rangeScope, side: 'new', lineStart: 12, lineEnd: 13 },
      { ...rangeScope, side: 'old', lineStart: 2, lineEnd: 3 },
    ],
  }] },
})

beforeEach(() => setActivePinia(createPinia()))

describe('GcReviewPlanFileRow', () => {
  it('places the basename above chips and covered line counts', () => {
    const wrapper = mount(GcReviewPlanFileRow, { props: { file, expanded: false } })
    const rows = wrapper.findAll('.review-plan-file-row')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(1)
    expect(wrapper.get('.review-plan-file-directory').text()).toBe('crates/providers/src/')
    expect(wrapper.get('.review-plan-file-basename').text()).toBe('github_adapter.rs')
    expect(wrapper.get('.review-plan-file-path').attributes('title')).toContain(file.previousPath)
    const chips = wrapper.findAll('.review-plan-file-meta [data-review-kind], .review-plan-file-meta [data-review-priority]')
    expect(chips.length).toBeGreaterThan(0)
    expect(chips).toHaveLength(2)
    expect(wrapper.get('.review-plan-file-changes').text()).toBe('+4 / −2')
  })

  it('uses a checkbox for review status and retains disclosure control', async () => {
    const marks = useReviewMarksStore()
    const wrapper = mount(GcReviewPlanFileRow, { props: { file, expanded: false } })
    const checkboxes = wrapper.findAll('input[type="checkbox"]')
    expect(checkboxes.length).toBeGreaterThan(0)
    expect(checkboxes).toHaveLength(1)
    expect(checkboxes[0]!.attributes('aria-label')).toBe('Mark reviewed')
    expect((checkboxes[0]!.element as HTMLInputElement).checked).toBe(false)
    const buttons = wrapper.findAll('button')
    expect(buttons.length).toBeGreaterThan(0)
    expect(buttons).toHaveLength(1)
    marks.marks.current = [{ headOid, nodeId: { kind: 'file', fileId: file.id }, contentAnchor: null }]
    await wrapper.vm.$nextTick()
    expect((checkboxes[0]!.element as HTMLInputElement).checked).toBe(true)
    expect(checkboxes[0]!.attributes('aria-label')).toBe('Clear reviewed mark')
    await wrapper.get('.review-plan-file-disclosure').trigger('click')
    expect(wrapper.emitted('toggle')).toHaveLength(1)
  })
})
