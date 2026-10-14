import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import type { Pinia } from 'pinia'
import { defineComponent, h } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcReviewCommentableDiff from '@/components/organisms/GcReviewCommentableDiff.vue'
import { useSettingsStore } from '@/stores/settings'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useMessagesStore } from '@/stores/messages'
import type { ReviewDraftTabState } from '@/stores/reviewDrafts'
import type { DiffHunk, DiffLine, ReviewDraftDto } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  saveReviewDraft: vi.fn(),
  resolveReviewTabRepository: vi.fn(),
  deleteDraftComment: vi.fn(),
  discardReviewDraft: vi.fn(),
  submitReviewDraft: vi.fn(),
  confirmReviewDraftSubmission: vi.fn(),
  reopenUnconfirmedReviewDraft: vi.fn(),
  computeAnchorContextHash: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const TAB_ID = 'tab-session'
const BASE_OID = 'a'.repeat(40)
const HEAD_OID = 'b'.repeat(40)
const PERSISTED_COMMENT_ID = 'comment-1'
let pinia: Pinia
const line: DiffLine = {
  origin: 'addition', oldLineno: null, newLineno: 7,
  content: 'const answer = 42\n', rawContent: [...new TextEncoder().encode('const answer = 42\n')],
}
const hunks: DiffHunk[] = [{
  selection: null,
  header: '@@ -0,0 +7,1 @@', oldStart: 0, oldLines: 0, newStart: 7, newLines: 1,
  lines: [line],
}]

const DependencyInsightsStub = defineComponent({
  setup(_, { slots }) {
    return () => h('div', slots.default?.({ decorations: undefined, interact: () => {} }))
  },
})
const VirtualDiffStub = defineComponent({
  setup(_, { slots }) {
    return () => h('div', [
      slots['line-affordance']?.({ line }),
      slots['line-actions']?.({ line }),
    ])
  },
})
const contextLine: DiffLine = { ...line, origin: 'context', oldLineno: 6 }
const SplitContextDiffStub = defineComponent({
  setup(_, { slots }) {
    return () => h('div', [
      slots['line-affordance']?.({ line: contextLine, side: 'old' }),
      slots['line-affordance']?.({ line: contextLine, side: 'new' }),
    ])
  },
})

function seedUnavailableRecord(): void {
  useReviewDraftsStore().records[TAB_ID] = {
    context: { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 42 },
    localRepositoryId: null,
    repoPath: null,
    pullRequestId: null,
    draft: null,
    syncState: 'unavailable',
    error: REVIEW_DRAFT_COPY.unavailable,
    submitting: false,
    submitError: null,
    receipt: null,
    persistedCommentIds: {},
    saveGeneration: 0,
    draftGeneration: 0,
    sessionDraft: null,
  } satisfies ReviewDraftTabState
}

function seedPersistedComment(): void {
  const record = useReviewDraftsStore().records[TAB_ID]
  if (record === undefined) throw new Error('Review draft record was not seeded')
  record.localRepositoryId = 'repo-id'
  record.pullRequestId = 'pr-1'
  record.syncState = 'saved'
  record.error = null
  record.persistedCommentIds = { [PERSISTED_COMMENT_ID]: true }
  record.draft = {
    id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: 'repo-id', worktreeId: null,
    baseOid: BASE_OID, headOid: HEAD_OID, state: 'drafting', verdict: 'pending', body: '', updatedAt: 0,
    comments: [{
      id: PERSISTED_COMMENT_ID, reviewDraftId: 'draft-1', path: 'src/example.ts', side: 'new',
      lineStart: 7, lineEnd: 7, contextHash: 'c'.repeat(64), body: 'Persisted note',
      anchorHeadOid: HEAD_OID, anchorState: 'fresh', updatedAt: 0,
    }],
  } satisfies ReviewDraftDto
}

async function expectPersistedRemoveFailure(expectedText: string): Promise<void> {
  seedPersistedComment()
  const wrapper = mountDiff()
  const removeButtons = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.removeDraftComment)
  expect(removeButtons.length).toBeGreaterThan(0)
  expect(removeButtons).toHaveLength(1)
  await removeButtons[0]!.trigger('click')
  await flushPromises()

  expect(commands.deleteDraftComment).toHaveBeenCalledTimes(1)
  expect(commands.deleteDraftComment).toHaveBeenCalledWith(PERSISTED_COMMENT_ID)
  const retainedComments = useReviewDraftsStore().records[TAB_ID]?.draft?.comments
  expect(retainedComments?.length).toBeGreaterThan(0)
  expect(retainedComments).toHaveLength(1)
  const messages = useMessagesStore().items
  expect(messages.length).toBeGreaterThan(0)
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ key: `review-draft:remove-comment:${TAB_ID}`, text: expectedText, count: 1 })
  wrapper.unmount()
}

function mountDiff() {
  return mount(GcReviewCommentableDiff, {
    props: {
      hunks, path: 'src/example.ts', reviewTabId: TAB_ID,
      baseOid: BASE_OID, headOid: HEAD_OID, localAnalysisMode: true,
    },
    global: {
      plugins: [pinia],
      stubs: {
        GcDependencyDiffInsights: DependencyInsightsStub,
        GcVirtualDiff: VirtualDiffStub,
      },
    },
  })
}

describe('GcReviewCommentableDiff session comments', () => {
  beforeEach(() => {
    pinia = createPinia()
    setActivePinia(pinia)
    vi.clearAllMocks()
    seedUnavailableRecord()
  })

  it('reads the shared split layout', () => {
    expect(hunks.length).toBeGreaterThan(0)
    useSettingsStore().settings.diffLayout = 'split'
    const wrapper = mountDiff()
    expect(wrapper.get('[aria-selected="true"]').text()).toBe('Split')
  })

  it('opens below the selected line and keeps the saved comment across a remount', async () => {
    const wrapper = mountDiff()
    const trigger = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`)
    expect(trigger.attributes('disabled')).toBeUndefined()

    await trigger.trigger('click')
    expect(wrapper.find('[data-ui="pr-comment-composer"]').exists()).toBe(true)
    await wrapper.get('textarea').setValue('Keep this in the session')
    await wrapper.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.addComment)!.trigger('click')
    await flushPromises()

    expect(useReviewDraftsStore().records[TAB_ID]?.sessionDraft?.comments).toHaveLength(1)
    expect(commands.computeAnchorContextHash).not.toHaveBeenCalled()
    wrapper.unmount()

    const remounted = mountDiff()
    expect(remounted.text()).toContain('Keep this in the session')
    expect(remounted.text()).toContain(REVIEW_DRAFT_COPY.pending)
    await remounted.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.editComment)!.trigger('click')
    expect((remounted.get('textarea').element as HTMLTextAreaElement).value).toBe('Keep this in the session')
    await remounted.get('textarea').setValue('Edited in the session')
    await remounted.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.saveDraft)!.trigger('click')
    expect(useReviewDraftsStore().records[TAB_ID]?.sessionDraft?.comments[0]?.body).toBe('Edited in the session')
  })

  it('restores unsaved anchored text after remount and clears it on submit or discard', async () => {
    const wrapper = mountDiff()
    await wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`).trigger('click')
    await wrapper.get('textarea').setValue('Unsaved finding')
    expect(useReviewDraftsStore().composerBody(TAB_ID, BASE_OID, HEAD_OID, 'src/example.ts', 'new', 7)).toBe('Unsaved finding')
    wrapper.unmount()

    const remounted = mountDiff()
    await remounted.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`).trigger('click')
    expect((remounted.get('textarea').element as HTMLTextAreaElement).value).toBe('Unsaved finding')
    await remounted.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.addComment)!.trigger('click')
    await flushPromises()
    expect(useReviewDraftsStore().composerBody(TAB_ID, BASE_OID, HEAD_OID, 'src/example.ts', 'new', 7)).toBe('')

    await remounted.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`).trigger('click')
    expect((remounted.get('textarea').element as HTMLTextAreaElement).value).toBe('')
    await remounted.get('textarea').setValue('Discard this')
    await remounted.get('[data-ui="pr-comment-composer"]').findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.cancel)!.trigger('click')
    const confirm = remounted.get('[role="alertdialog"]')
    expect(confirm.attributes('aria-label')).toBe(REVIEW_DRAFT_COPY.discardTitle)
    expect(useReviewDraftsStore().composerBody(TAB_ID, BASE_OID, HEAD_OID, 'src/example.ts', 'new', 7)).toBe('Discard this')
    await confirm.findAll('.gc-modal-actions button')[1]!.trigger('click')
    expect(useReviewDraftsStore().composerBody(TAB_ID, BASE_OID, HEAD_OID, 'src/example.ts', 'new', 7)).toBe('')
  })

  it('shows the discard confirmation for unsaved text restored after a remount', async () => {
    const wrapper = mountDiff()
    await wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`).trigger('click')
    await wrapper.get('textarea').setValue('Restored but unsaved')
    wrapper.unmount()

    const remounted = mountDiff()
    await remounted.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`).trigger('click')
    expect((remounted.get('textarea').element as HTMLTextAreaElement).value).toBe('Restored but unsaved')
    await remounted.get('[data-ui="pr-comment-composer"]').findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.cancel)!.trigger('click')
    const confirm = remounted.get('[role="alertdialog"]')
    expect(confirm.attributes('aria-label')).toBe(REVIEW_DRAFT_COPY.discardTitle)

    await confirm.findAll('.gc-modal-actions button')[0]!.trigger('click')
    expect(remounted.find('[role="alertdialog"]').exists()).toBe(false)
    expect((remounted.get('textarea').element as HTMLTextAreaElement).value).toBe('Restored but unsaved')

    await remounted.get('[data-ui="pr-comment-composer"]').findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.cancel)!.trigger('click')
    await remounted.findAll('[role="alertdialog"] .gc-modal-actions button')[1]!.trigger('click')
    expect(useReviewDraftsStore().composerBody(TAB_ID, BASE_OID, HEAD_OID, 'src/example.ts', 'new', 7)).toBe('')
  })

  it('keeps the original text after cancelling an edit and does not leak it into the next edit', async () => {
    const wrapper = mountDiff()
    await wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`).trigger('click')
    await wrapper.get('textarea').setValue('Original text')
    await wrapper.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.addComment)!.trigger('click')
    await flushPromises()

    await wrapper.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.editComment)!.trigger('click')
    await wrapper.get('textarea').setValue('Changed but not saved')
    await wrapper.get('[data-ui="pr-comment-composer"]').findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.cancel)!.trigger('click')
    const confirm = wrapper.get('[role="alertdialog"]')
    expect(confirm.attributes('aria-label')).toBe(REVIEW_DRAFT_COPY.discardTitle)
    await confirm.findAll('.gc-modal-actions button')[1]!.trigger('click')
    expect(useReviewDraftsStore().records[TAB_ID]?.sessionDraft?.comments[0]?.body).toBe('Original text')

    await wrapper.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.editComment)!.trigger('click')
    expect((wrapper.get('textarea').element as HTMLTextAreaElement).value).toBe('Original text')
    await wrapper.get('[data-ui="pr-comment-composer"]').findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.cancel)!.trigger('click')
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
  })

  it('labels the draft remove button distinctly from the composer cancel action', async () => {
    const wrapper = mountDiff()
    await wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`).trigger('click')
    await wrapper.get('textarea').setValue('Pending note')
    await wrapper.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.addComment)!.trigger('click')
    await flushPromises()

    const removeButton = wrapper.findAll('button').find((button) => button.text() === REVIEW_DRAFT_COPY.removeDraftComment)
    expect(removeButton).toBeDefined()
    expect(removeButton!.text()).not.toBe(REVIEW_DRAFT_COPY.cancel)
    await removeButton!.trigger('click')
    await flushPromises()
    expect(useReviewDraftsStore().records[TAB_ID]?.sessionDraft?.comments).toHaveLength(0)
  })

  it('publishes one message when persisted comment removal returns an IPC error', async () => {
    commands.deleteDraftComment.mockResolvedValue({ status: 'error', error: { code: 'storage', message: 'Deletion failed' } })
    await expectPersistedRemoveFailure('Deletion failed')
  })

  it('publishes one message when persisted comment removal returns false', async () => {
    commands.deleteDraftComment.mockResolvedValue({ status: 'ok', data: false })
    await expectPersistedRemoveFailure(REVIEW_DRAFT_COPY.deleteFailed)
  })

  it('NGG-1667 keeps a blocked comment button focusable and explains why it is blocked', async () => {
    useReviewDraftsStore().records[TAB_ID]!.syncState = 'resolving'
    const wrapper = mountDiff()
    const button = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts')}"]`)
    expect(button.attributes('aria-disabled')).toBe('true')
    expect(button.attributes('disabled')).toBeUndefined()
    expect(button.attributes('title')).toBe(REVIEW_DRAFT_COPY.resolvingTitle)
    expect(button.attributes('aria-description')).toBe(REVIEW_DRAFT_COPY.resolvingTitle)
    await button.trigger('click')
    expect(wrapper.find('[data-ui="pr-comment-composer"]').exists()).toBe(false)
  })

  it('NGG-1667 renders one comment button for a split context line', () => {
    const wrapper = mount(GcReviewCommentableDiff, {
      props: { hunks, path: 'src/example.ts', reviewTabId: TAB_ID, baseOid: BASE_OID, headOid: HEAD_OID },
      global: {
        plugins: [pinia],
        stubs: {
          GcDependencyDiffInsights: DependencyInsightsStub,
          GcVirtualDiff: SplitContextDiffStub,
          },
      },
    })
    const buttons = wrapper.findAll('.line-comment-affordance')
    expect(buttons).toHaveLength(1)
    expect(buttons[0]!.attributes('aria-label')).toBe(REVIEW_DRAFT_COPY.addCommentInFile('new', 7, 'src/example.ts'))
  })
})
