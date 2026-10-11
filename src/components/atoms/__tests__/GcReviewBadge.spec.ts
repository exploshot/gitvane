import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewBadge from '@/components/atoms/GcReviewBadge.vue'
import { REVIEW_CHANGE_KIND_LABELS, REVIEW_PRIORITY_LABELS } from '@/constants/reviewAnalysis'

describe('GcReviewBadge', () => {
  it('retains the kind label, group and selector', () => {
    const wrapper = mount(GcReviewBadge, { props: { variant: 'kind', value: 'snapshot' } })
    expect(wrapper.text()).toBe(REVIEW_CHANGE_KIND_LABELS.snapshot)
    expect(wrapper.classes()).toContain('gc-review-kind-badge')
    expect(wrapper.attributes('data-review-kind')).toBe('snapshot')
    expect(wrapper.attributes('data-review-kind-group')).toBe('noise')
    expect(wrapper.attributes('data-review-priority')).toBeUndefined()
  })

  it('retains the priority label and selector', () => {
    const wrapper = mount(GcReviewBadge, { props: { variant: 'priority', value: 'primary' } })
    expect(wrapper.text()).toBe(REVIEW_PRIORITY_LABELS.primary)
    expect(wrapper.classes()).toContain('gc-review-priority-badge')
    expect(wrapper.attributes('data-review-priority')).toBe('primary')
    expect(wrapper.attributes('data-review-kind')).toBeUndefined()
  })
})
