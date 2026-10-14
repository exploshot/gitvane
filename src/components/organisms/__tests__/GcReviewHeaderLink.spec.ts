import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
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
  it('puts the session-only warning in a visible banner with the link action', async () => {
    const wrapper = mount(GcReviewHeader, { props: {
      detail, draftNotice: REVIEW_DRAFT_COPY.unavailable, draftWarning: true, draftCanLink: true,
      canAnalyze: false,
    } })
    const banner = wrapper.get('.review-draft-warning')
    expect(banner.text()).toContain(REVIEW_DRAFT_COPY.unavailable)
    const actions = banner.findAll('button')
    expect(actions).toHaveLength(1)
    expect(actions[0]?.text()).toBe(REVIEW_ANALYSIS_COPY.linkLocalRepository)
    expect(wrapper.find('.review-supporting-meta').text()).not.toContain(REVIEW_DRAFT_COPY.unavailable)
    await actions[0]?.trigger('click')
    expect(wrapper.emitted('linkRepository')).toHaveLength(1)
  })

  it('removes the warning once drafts are durable', () => {
    const wrapper = mount(GcReviewHeader, { props: {
      detail, draftNotice: REVIEW_DRAFT_COPY.persisted, draftWarning: false,
    } })
    expect(wrapper.find('.review-draft-warning').exists()).toBe(false)
    expect(wrapper.get('.review-autosave-badge').attributes('title')).toBe(REVIEW_DRAFT_COPY.persisted)
  })
})
