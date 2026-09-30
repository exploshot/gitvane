import { createPinia, setActivePinia } from 'pinia'
import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import { PROVIDER_COPY } from '@/constants/providers'
import { REVIEW_DIFF_COPY } from '@/constants/reviewDiff'
import { DETAIL_SHA_LENGTH } from '@/constants/repositoryView'
import type { ProviderReviewDetail } from '@/types/generated/bindings'

const HEAD_OID = 'b'.repeat(40)
const detail: ProviderReviewDetail = {
  request: {
    id: 'review-id', number: 7, title: 'Review title', body: '', state: 'open', draft: false,
    author: 'author', sourceBranch: 'topic', targetBranch: 'main', headOid: HEAD_OID,
    baseOid: 'a'.repeat(40), changedFiles: null, fromFork: false, webUrl: 'https://example.test/review', updatedAt: '',
  },
  files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
  checks: { items: [], nextCursor: null }, statuses: { items: [], nextCursor: null },
  actions: [], diagnostics: [],
}

beforeEach(() => setActivePinia(createPinia()))
afterEach(() => vi.unstubAllGlobals())

describe('GcReviewHeader', () => {
  it('keeps navigation out of the header and exposes the shortened copyable head oid', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    const wrapper = mount(GcReviewHeader, { props: { detail, mode: 'files' } })
    expect(wrapper.text()).not.toContain(PROVIDER_COPY.back)
    expect(wrapper.get('[data-ui="oid-token.value"]').text()).toBe(HEAD_OID.slice(0, DETAIL_SHA_LENGTH))
    expect(wrapper.get('[data-ui="oid-token.value"]').attributes('title')).toBe(HEAD_OID)
    expect(wrapper.get('[aria-label="' + REVIEW_DIFF_COPY.actions + '"]')).toBeDefined()
    await wrapper.get('[data-ui="oid-token.copy"]').trigger('click')
    expect(writeText).toHaveBeenCalledWith(HEAD_OID)
    wrapper.unmount()
  })
})
