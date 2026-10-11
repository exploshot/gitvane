import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'

function group(): ReviewFoldGroup {
  return {
    id: 'fold-1',
    parentId: 'stack-1',
    reviewPriority: 'skim',
    changeKind: 'docs',
    nodeIds: [{ kind: 'file', fileId: 'readme' }],
    branchCount: 2,
    sectionCount: 5,
    changedLineCount: 40,
  }
}

describe('GcReviewFoldCard', () => {
  it('summarizes by section and line count, not branch count', () => {
    const wrapper = mount(GcReviewFoldCard, { props: { group: group() } })
    expect(wrapper.get('.review-fold-summary').text()).toBe(REVIEW_ANALYSIS_COPY.foldCardSummary(5, 40))
    expect(wrapper.get('[data-count-badge]').text()).toContain('5')
    expect(wrapper.text()).not.toContain('branch')
  })

  it('emits unfold on click', async () => {
    const wrapper = mount(GcReviewFoldCard, { props: { group: group() } })
    await wrapper.trigger('click')
    expect(wrapper.emitted('unfold')?.[0]).toEqual([group()])
  })
})
