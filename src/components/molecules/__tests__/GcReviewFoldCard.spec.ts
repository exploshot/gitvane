import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import { REVIEW_ANALYSIS_COPY, REVIEW_CONSTELLATION_COPY } from '@/constants/reviewAnalysis'
import { REVIEW_CANVAS_FOLD_HEIGHT_PX, REVIEW_CANVAS_FOLD_WIDTH_PX } from '@/constants/reviewCanvas'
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

  it('separates the folded count from the first hidden title in a roomy pill', () => {
    const title = 'The first folded review section'
    const wrapper = mount(GcReviewFoldCard, { props: { group: group(), previewTitle: title } })
    const summaries = wrapper.findAll('.review-fold-summary')
    const previews = wrapper.findAll('.review-fold-preview')
    expect(summaries.length).toBeGreaterThan(0)
    expect(previews.length).toBeGreaterThan(0)
    expect(wrapper.text()).toContain(`${REVIEW_ANALYSIS_COPY.foldCardSummary(5, 40)}${REVIEW_CONSTELLATION_COPY.foldSeparator}${REVIEW_CONSTELLATION_COPY.foldPreview(title)}`)
    expect(REVIEW_CANVAS_FOLD_WIDTH_PX).toBeGreaterThan(240)
    expect(REVIEW_CANVAS_FOLD_HEIGHT_PX).toBeGreaterThan(48)
  })
})
