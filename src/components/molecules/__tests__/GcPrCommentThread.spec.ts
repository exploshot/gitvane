import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import type { ReviewThreadComment } from '@/constants/reviewDrafts'

function comment(overrides: Partial<ReviewThreadComment> = {}): ReviewThreadComment {
  return { id: 'c1', author: 'reviewer', body: 'Please clarify', createdAtSeconds: 1704067200, resolved: false, ...overrides }
}

describe('GcPrCommentThread', () => {
  it('never renders a delete affordance, even when the comment data carries a stale pending flag', () => {
    const withStalePendingFlag = { ...comment(), pending: true } as unknown as ReviewThreadComment
    const wrapper = mount(GcPrCommentThread, { props: { comments: [withStalePendingFlag], prAuthor: 'author', resolved: false } })
    expect(wrapper.find('.rv-thread-delete').exists()).toBe(false)
    expect(wrapper.findAll('button').some((button) => button.text() === REVIEW_DRAFT_COPY.cancel)).toBe(false)
  })

  it('never renders a pending badge on a submitted comment', () => {
    const withStalePendingFlag = { ...comment(), pending: true } as unknown as ReviewThreadComment
    const wrapper = mount(GcPrCommentThread, { props: { comments: [withStalePendingFlag], prAuthor: 'author', resolved: false } })
    expect(wrapper.find('.rv-thread-pending').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REVIEW_DRAFT_COPY.pending)
  })
})
