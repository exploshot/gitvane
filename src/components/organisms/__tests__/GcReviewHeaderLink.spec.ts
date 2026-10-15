import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import { REVIEW_ANALYSIS_COPY, REVIEW_RECOVERY_COPY } from '@/constants/reviewAnalysis'
import { PROVIDER_COPY } from '@/constants/providers'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import type { ProviderReviewDetail } from '@/types/generated/bindings'

const detail: ProviderReviewDetail = {
  request: {
    id: '7', number: 7, title: 'Review', body: '', state: 'open', draft: false,
    author: 'author', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40),
    baseOid: null, changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/7', updatedAt: '',
  },
  files: { items: [], nextCursor: null },
  comments: { items: [], nextCursor: null },
  checks: { items: [], nextCursor: null, diagnostics: [] },
  statuses: { items: [], nextCursor: null, diagnostics: [] },
  actions: [], diagnostics: [],
}

describe('review header draft persistence warning', () => {
  it('puts the session-only warning in a visible banner without inline recovery', () => {
    const wrapper = mount(GcReviewHeader, { props: {
      detail, draftNotice: REVIEW_DRAFT_COPY.unavailable, draftWarning: true,
      canAnalyze: false,
    } })
    const banner = wrapper.get('.review-draft-warning')
    expect(banner.text()).toContain(REVIEW_DRAFT_COPY.unavailable)
    const actions = banner.findAll('button')
    expect(actions).toHaveLength(0)
    expect(wrapper.find('.review-supporting-meta').text()).not.toContain(REVIEW_DRAFT_COPY.unavailable)
  })

  it('removes the warning once drafts are durable', () => {
    const wrapper = mount(GcReviewHeader, { props: {
      detail, draftNotice: REVIEW_DRAFT_COPY.persisted, draftWarning: false,
    } })
    expect(wrapper.find('.review-draft-warning').exists()).toBe(false)
    expect(wrapper.get('.review-autosave-badge').attributes('title')).toBe(REVIEW_DRAFT_COPY.persisted)
  })

  it('keeps Analyze and Refresh without an inline Sync and Retry action', async () => {
    const wrapper = mount(GcReviewHeader, { props: {
      detail, canAnalyze: true, draftNotice: REVIEW_DRAFT_COPY.unavailable, draftWarning: true,
    }, attachTo: document.body })
    await wrapper.get('[data-ui="menu-button.trigger"]').trigger('click')
    expect(document.body.textContent).toContain(REVIEW_ANALYSIS_COPY.analyze)
    expect(document.body.textContent).toContain(PROVIDER_COPY.refresh)
    expect(document.body.textContent).not.toContain(REVIEW_RECOVERY_COPY.syncAndRetry)
    expect(document.body.querySelector('[data-review-recover]')).toBeNull()
    wrapper.unmount()
  })
})
