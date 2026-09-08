import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import type { ProviderReviewDetail } from '@/types/generated/bindings'

const detail: ProviderReviewDetail = {
  request: { id: '1', number: 1, title: 'Fixture review', body: '', state: 'open', draft: false,
    author: 'reviewer', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40), baseOid: null,
    fromFork: false, webUrl: 'https://gitlab.com/group/project/-/merge_requests/1', updatedAt: '' },
  files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
  checks: { items: [], nextCursor: null }, statuses: { items: [], nextCursor: null }, actions: [], diagnostics: [],
}
describe('provider review permissions', () => {
  it('disables the submit action when the connected account has read-only capabilities', async () => {
    const wrapper = mount(GcProviderReview, { props: { detail, draft: 'Preserved draft', action: 'comment', kind: 'gitLab',
      busy: false, submitting: false, receipt: null } })
    const submit = wrapper.findAll('button').find(button => button.text() === copy.submit)!
    expect(submit.attributes('disabled')).toBeDefined()
    await submit.trigger('click')
    expect(wrapper.emitted('submit')).toBeUndefined()
    await wrapper.setProps({ detail: { ...detail, actions: ['comment'] } })
    expect(submit.attributes('disabled')).toBeUndefined()
    await submit.trigger('click')
    expect(wrapper.emitted('submit')).toHaveLength(1)
    wrapper.unmount()
  })
})
