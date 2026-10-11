import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcPrFinishReviewModal from '@/components/organisms/GcPrFinishReviewModal.vue'
import { MAX_REVIEW_SUMMARY_BYTES, REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { useMessagesStore } from '@/stores/messages'

beforeEach(() => setActivePinia(createPinia()))

describe('GcPrFinishReviewModal', () => {
  it('records submission failure while keeping summary validation inline', () => {
    const wrapper = mount(GcPrFinishReviewModal, {
      props: { open: true, comments: [], submitError: 'Submission failed' },
      global: { stubs: { teleport: true } },
    })
    expect(useMessagesStore().items[0]?.text).toBe('Submission failed')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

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

  it('bounds a large pasted summary before encoding it', async () => {
    const wrapper = mount(GcPrFinishReviewModal, {
      props: { open: true, comments: [] },
      global: { stubs: { teleport: true } },
    })
    const encode = vi.spyOn(TextEncoder.prototype, 'encode')
    const summary = wrapper.get('textarea')
    expect(summary.attributes('maxlength')).toBe(String(MAX_REVIEW_SUMMARY_BYTES))

    try {
      await summary.setValue('a'.repeat(MAX_REVIEW_SUMMARY_BYTES * 2))

      expect((summary.element as HTMLTextAreaElement).value).toHaveLength(MAX_REVIEW_SUMMARY_BYTES)
      expect(encode.mock.calls.length).toBeGreaterThan(0)
      expect(encode.mock.calls.every(([value]) => value !== undefined && value.length <= MAX_REVIEW_SUMMARY_BYTES)).toBe(true)
      expect(wrapper.find('[data-ui="pr-finish-review-modal.summary-error"]').exists()).toBe(false)
      const submit = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.submit)
      expect(submit).toBeDefined()
      await submit?.trigger('click')
      expect(wrapper.emitted('submit')?.[0]?.[1]).toHaveLength(MAX_REVIEW_SUMMARY_BYTES)
    } finally {
      encode.mockRestore()
    }
  })

  it('does not split a pasted Unicode character at the input limit', async () => {
    const wrapper = mount(GcPrFinishReviewModal, {
      props: { open: true, comments: [] },
      global: { stubs: { teleport: true } },
    })
    const summary = wrapper.get('textarea')
    const prefix = 'a'.repeat(MAX_REVIEW_SUMMARY_BYTES - 1)
    await summary.setValue(`${prefix}😀`)

    expect((summary.element as HTMLTextAreaElement).value).toBe(prefix)
    const submit = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.submit)
    expect(submit).toBeDefined()
    await submit?.trigger('click')
    expect(wrapper.emitted('submit')?.[0]?.[1]).toBe(prefix)
  })
})
