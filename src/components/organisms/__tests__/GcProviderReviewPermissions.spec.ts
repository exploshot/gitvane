import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import type { ProviderReviewDetail } from '@/types/generated/bindings'

const detail: ProviderReviewDetail = {
  request: { id: '1', number: 1, title: 'Fixture review', body: '', state: 'open', draft: false,
    author: 'reviewer', sourceBranch: 'topic', targetBranch: 'main', headOid: 'a'.repeat(40), baseOid: null,
    fromFork: false, webUrl: 'https://gitlab.com/group/project/-/merge_requests/1', updatedAt: '', changedFiles: null },
  files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
  checks: { items: [], nextCursor: null }, statuses: { items: [], nextCursor: null }, actions: [], diagnostics: [],
}
describe('provider review permissions', () => {
  it('disables the submit action when the connected account has read-only capabilities', async () => {
    const wrapper = mount(GcProviderReview, { global: { plugins: [createPinia()] }, props: { id: 'tab-1', detail, draft: 'Preserved draft', action: 'comment', kind: 'gitLab',
      busy: false, submitting: false, receipt: null } })
    await wrapper.findAll('button').find(button => button.text() === copy.review)!.trigger('click')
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

  it('keeps the selected diff and the draft intact when toolbar navigation changes sections', async () => {
    const populated: ProviderReviewDetail = { ...detail,
      files: { items: [
        { path: 'first.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 0, binary: false, patch: '@@ -0,0 +1,1 @@\n+first\n' },
        { path: 'second.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 0, binary: false, patch: '@@ -0,0 +1,1 @@\n+second\n' },
      ], nextCursor: null },
      comments: { items: [{ id: 'thread-comment', threadId: 'thread', author: 'Reviewer', body: 'Please check this',
        createdAt: '', path: 'second.ts', line: 1, headOid: detail.request.headOid, resolved: false }], nextCursor: null },
    }
    const wrapper = mount(GcProviderReview, { global: { plugins: [createPinia()] }, props: { id: 'tab-1', detail: populated, draft: 'Kept draft', action: 'comment', kind: 'gitLab',
      busy: false, submitting: false, receipt: null } })
    await wrapper.findAll('button').find(button => button.text() === copy.review)!.trigger('click')
    const files = wrapper.findAll('[data-file-index]')
    expect(files.length).toBe(populated.files.items.length)
    expect(files.length).toBeGreaterThan(1)
    await files[1]!.trigger('click')
    expect(wrapper.get('[data-ui="pr-diff-pane"]').text()).toContain('second')
    wrapper.vm.showSection('comments')
    await wrapper.vm.$nextTick()
    expect(wrapper.find('.review-files').exists()).toBe(false)
    expect(wrapper.findAll('.review-comments article')).toHaveLength(1)
    expect(wrapper.get('.review-comments').text()).toContain('Please check this')
    wrapper.vm.showSection('files')
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-ui="pr-diff-pane"]').text()).toContain('second')
    expect(wrapper.get('textarea').element.value).toBe('Kept draft')
    expect(wrapper.emitted('submit')).toBeUndefined()
    wrapper.unmount()
  })

})
