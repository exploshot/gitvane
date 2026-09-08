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

  it('keeps populated file islands and the draft intact when toolbar navigation changes sections', async () => {
    const populated: ProviderReviewDetail = { ...detail,
      files: { items: [
        { path: 'first.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 0, binary: false, patch: '+first' },
        { path: 'second.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 0, binary: false, patch: '+second' },
      ], nextCursor: null },
      comments: { items: [{ id: 'thread-comment', threadId: 'thread', author: 'Reviewer', body: 'Please check this',
        createdAt: '', path: 'second.ts', line: 1, headOid: detail.request.headOid, resolved: false }], nextCursor: null },
    }
    const wrapper = mount(GcProviderReview, { props: { detail: populated, draft: 'Kept draft', action: 'comment', kind: 'gitLab',
      busy: false, submitting: false, receipt: null } })
    const files = wrapper.findAll('.review-file-list > button')
    expect(files.length).toBeGreaterThan(1)
    await files[1]!.trigger('click')
    expect(wrapper.get('.review-diff').text()).toContain('+second')
    expect(wrapper.get('.review-file-list').classes()).toContain('gc-island')
    expect(wrapper.get('.review-diff').classes()).toContain('gc-island')
    wrapper.vm.showSection('comments')
    await wrapper.vm.$nextTick()
    expect(wrapper.find('.review-files').exists()).toBe(false)
    expect(wrapper.findAll('.review-comments article')).toHaveLength(1)
    expect(wrapper.get('.review-comments').text()).toContain('Please check this')
    wrapper.vm.showSection('files')
    await wrapper.vm.$nextTick()
    expect(wrapper.get('.review-diff').text()).toContain('+second')
    expect(wrapper.get('textarea').element.value).toBe('Kept draft')
    expect(wrapper.emitted('submit')).toBeUndefined()
    wrapper.unmount()
  })

})
