import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcPrFinishReviewModal from '@/components/organisms/GcPrFinishReviewModal.vue'
import { MAX_REVIEW_SUMMARY_BYTES, REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'

describe('GcPrFinishReviewModal', () => {
  it('rejects summaries over the UTF-8 byte limit and permits the boundary', async () => {
    const wrapper = mount(GcPrFinishReviewModal, {
      props: { open: true, comments: [] },
      global: { stubs: { teleport: true } },
    })
    const summary = wrapper.get('textarea')
    const submit = () => wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.submit)!

    await summary.setValue('é'.repeat(MAX_REVIEW_SUMMARY_BYTES / 2 + 1))
    expect(wrapper.get('[data-ui="pr-finish-review-modal.summary-error"]').text()).toBe(REVIEW_DRAFT_COPY.summaryTooLong)
    expect(submit().attributes('disabled')).toBeDefined()
    await submit().trigger('click')
    expect(wrapper.emitted('submit')).toBeUndefined()

    await summary.setValue('é'.repeat(MAX_REVIEW_SUMMARY_BYTES / 2))
    expect(wrapper.find('[data-ui="pr-finish-review-modal.summary-error"]').exists()).toBe(false)
    expect(submit().attributes('disabled')).toBeUndefined()
    await submit().trigger('click')
    expect(wrapper.emitted('submit')).toHaveLength(1)
    expect(wrapper.emitted('submit')?.[0]?.[1]).toHaveLength(MAX_REVIEW_SUMMARY_BYTES / 2)
  })
})
