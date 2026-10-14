import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcButton from '@/components/atoms/GcButton.vue'
import GcReviewLineComment from '@/components/organisms/GcReviewLineComment.vue'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import type { ReviewSessionComment } from '@/stores/reviewDrafts'
import type { DiffLine } from '@/types/generated/bindings'

const line: DiffLine = {
  origin: 'addition', oldLineno: null, newLineno: 7,
  content: 'line content\n', rawContent: [...new TextEncoder().encode('line content\n')],
}
const draft: ReviewSessionComment = {
  id: 'draft-1', path: 'src/example.ts', side: 'new', lineStart: 7, lineEnd: 7,
  anchorHeadOid: 'head-1', body: 'Pending note', updatedAt: 1,
}

describe('GcReviewLineComment', () => {
  it('renders the published thread, pending draft, and active composer', () => {
    const wrapper = mount(GcReviewLineComment, {
      props: {
        path: 'src/example.ts', line,
        thread: [{ id: 'thread-1', author: 'reviewer', body: 'Published note', createdAtSeconds: null, resolved: false }],
        drafts: [draft], prAuthor: 'author', resolved: false, replying: false,
        editingCommentId: null, activeComposer: true, composerBody: '',
        contextLabel: REVIEW_DRAFT_COPY.addComment, statusLabel: undefined,
        saving: false, disabled: false, buttonSize: 'micro', buttonVariant: 'link',
        flushInlineMargin: false,
      },
    })

    expect(wrapper.findAll('[data-ui="pr-comment-thread"]')).toHaveLength(1)
    expect(wrapper.text()).toContain('Published note')
    expect(wrapper.text()).toContain('Pending note')
    expect(wrapper.findAll('[data-ui="pr-comment-composer"]')).toHaveLength(1)
    expect(wrapper.text()).toContain(REVIEW_DRAFT_COPY.pending)
    expect(wrapper.findAllComponents(GcButton).find(button => button.text() === REVIEW_DRAFT_COPY.editComment)?.props('size')).toBe('micro')
    expect(wrapper.findAllComponents(GcButton).find(button => button.text() === REVIEW_DRAFT_COPY.removeDraftComment)?.props('variant')).toBe('link')
  })
})
