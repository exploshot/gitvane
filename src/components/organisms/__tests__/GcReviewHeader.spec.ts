import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { SHORT_OID_LENGTH } from '@/constants/oid'
import { createPinia, setActivePinia } from 'pinia'
import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { PROVIDER_COPY } from '@/constants/providers'
import { REVIEW_DIFF_COPY } from '@/constants/reviewDiff'
import { REVIEW_DRAFT_COPY, REVIEW_DRAFT_SAVED_TIME_FORMAT } from '@/constants/reviewDrafts'
import { UI_LOCALE } from '@/constants/locale'
import type { LocalPullRequestRecord, ProviderReviewDetail } from '@/types/generated/bindings'

const HEAD_OID = 'b'.repeat(40)
const detail: ProviderReviewDetail = {
  request: {
    id: 'review-id', number: 7, title: 'Review title', body: '', state: 'open', draft: false,
    author: 'author', sourceBranch: 'topic', targetBranch: 'main', headOid: HEAD_OID,
    baseOid: 'a'.repeat(40), changedFiles: null, fromFork: false, webUrl: 'https://example.test/review', updatedAt: '',
  },
  files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
  checks: { items: [], nextCursor: null, diagnostics: [] }, statuses: { items: [], nextCursor: null, diagnostics: [] },
  actions: [], diagnostics: [],
}
const localRecord: LocalPullRequestRecord = {
  repository_identity: 'repository-1', id: 'local-review-1', title: 'Review local work', state: 'open',
  base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40), revision: 0, revision_oid: 'c'.repeat(40),
}

beforeEach(() => setActivePinia(createPinia()))
afterEach(() => vi.unstubAllGlobals())

describe('GcReviewHeader', () => {
  it('keeps navigation out of the header and renders whole branch names', () => {
    const request = { ...detail.request, title: 'Land stack [NGG-1455]', sourceBranch: 'p4/ngg-1455-stack-land' }
    const wrapper = mount(GcReviewHeader, {
      props: { detail: { ...detail, request } },
      global: { provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
        bindings: ref([{ repositoryPath: '/repo', connectionId: 'tracker', prefixes: ['NGG'] }]),
        provider: ref(null), id: 'issue-preview', active: () => false, enter: () => {},
        leave: () => {}, dismiss: () => {}, focusCard: () => {},
      } } },
    })
    expect(wrapper.find('[role="tablist"]').exists()).toBe(false)
    expect(wrapper.get('.review-title-text').text()).toBe('Land stack NGG-1455')
    expect(wrapper.get('.review-title-text').text()).not.toContain('[NGG-1455]')
    expect(wrapper.findAll('.review-title-text .issue-pill')).toHaveLength(1)
    expect(wrapper.findAll('.review-meta .issue-pill')).toHaveLength(0)
    expect(wrapper.findAll('.review-meta [title="p4/ngg-1455-stack-land"]')).toHaveLength(1)
    expect(wrapper.findAll('.review-meta [title="main"]')).toHaveLength(1)
  })

  it('shows the draft save time in a compact status chip', () => {
    const savedAt = 1_700_000_000
    const wrapper = mount(GcReviewHeader, { props: { detail, draftNotice: REVIEW_DRAFT_COPY.persisted, draftSavedAt: savedAt } })
    const expectedTime = new Intl.DateTimeFormat(UI_LOCALE, REVIEW_DRAFT_SAVED_TIME_FORMAT).format(new Date(savedAt * MILLISECONDS_PER_SECOND))
    expect(wrapper.get('.review-autosave-badge').text()).toBe(REVIEW_DRAFT_COPY.savedAt(expectedTime))
    expect(wrapper.get('.review-autosave-badge').attributes('title')).toBe(REVIEW_DRAFT_COPY.persisted)
  })

  it('shows the tab title, number, and repository before provider details load', () => {
    const wrapper = mount(GcReviewHeader, { props: {
      context: { connectionId: 'github|account', remoteId: 'repository', fullPath: 'owner/repository', number: 7 },
      fallbackTitle: '#7 Review title',
    } })

    expect(wrapper.get('.review-number').text()).toBe('#7')
    expect(wrapper.get('.review-title-text').text()).toBe('Review title')
    expect(wrapper.get('.review-meta').text()).toBe('owner/repository')
  })

  it('keeps provider review actions in one header group and one overflow menu', async () => {
    const wrapper = mount(GcReviewHeader, {
      props: { detail, hasDraft: true, draftCount: 2, canDiscard: true },
      slots: { actions: '<button type="button" role="menuitem">Local stack</button>' },
      attachTo: document.body,
    })
    const group = wrapper.get('.review-header-actions')
    expect(wrapper.find('.review-actions-bar').exists()).toBe(false)
    expect(group.find('[data-ui="preview.action"]').exists()).toBe(true)
    expect(group.find('[data-ui="review.action"]').text()).toBe(`${REVIEW_DRAFT_COPY.finishReview} (2)`)
    expect(group.find('[data-ui="review.discard"]').exists()).toBe(true)
    expect(group.findAll('[data-ui="menu-button.trigger"]')).toHaveLength(1)
    await group.get('[data-ui="menu-button.trigger"]').trigger('click')
    expect(document.body.textContent).toContain('Local stack')
    wrapper.unmount()
  })

  it('leaves analysis recovery in Messages when the header has a recovery type', async () => {
    const wrapper = mount(GcReviewHeader, {
      props: { detail, canRecover: true, canAnalyze: false },
      attachTo: document.body,
    })
    await wrapper.get('[data-ui="menu-button.trigger"]').trigger('click')
    expect(wrapper.find('[data-review-recover]').exists()).toBe(false)
    expect(wrapper.findAll('[data-ui="menu-button.trigger"]')).toHaveLength(1)
    wrapper.unmount()
  })

  it('shows Review without discard for a provider review without a draft', () => {
    const wrapper = mount(GcReviewHeader, { props: { detail } })
    expect(wrapper.get('[data-ui="review.action"]').text()).toBe(PROVIDER_COPY.review)
    expect(wrapper.find('[data-ui="review.discard"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-ui="menu-button.trigger"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-ui="oid-token.value"]')).toHaveLength(1)
    expect(wrapper.get('[data-ui="oid-token.value"]').text()).toBe(HEAD_OID.slice(0, SHORT_OID_LENGTH))
    wrapper.unmount()
  })

  it('keeps local review chrome in the header without provider actions', () => {
    const wrapper = mount(GcReviewHeader, { props: { localRecord } })
    expect(wrapper.find('[data-ui="review.action"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.action"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-ui="menu-button.trigger"]')).toHaveLength(1)
    wrapper.unmount()
  })

  it('keeps navigation out of the header and exposes the shortened copyable head oid', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    const wrapper = mount(GcReviewHeader, { props: { detail } })
    expect(wrapper.text()).not.toContain(PROVIDER_COPY.back)
    expect(wrapper.get('[data-ui="oid-token.value"]').text()).toBe(HEAD_OID.slice(0, SHORT_OID_LENGTH))
    const value = wrapper.get('[data-ui="oid-token.value"]')
    expect(value.attributes('title')).toBeUndefined()
    expect(wrapper.findAllComponents(GcTooltip).find(tooltip => tooltip.find('[data-ui="oid-token.value"]').exists())?.props('text')).toBe(HEAD_OID)
    expect(wrapper.get('[aria-label="' + REVIEW_DIFF_COPY.actions + '"]')).toBeDefined()
    await wrapper.get('[data-ui="oid-token.copy"]').trigger('click')
    expect(writeText).toHaveBeenCalledWith(HEAD_OID)
    wrapper.unmount()
  })
})
