import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcPrDiffViewer from '@/components/organisms/GcPrDiffViewer.vue'
import GcDiffHunk from '@/components/molecules/GcDiffHunk.vue'
import { REVIEW_DIFF_COPY, REVIEW_DIFF_MODE_OPTIONS } from '@/constants/reviewDiff'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { useReviewDiffPreferencesStore } from '@/stores/reviewDiffPreferences'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import type { ReviewDraftTabState } from '@/stores/reviewDrafts'
import type { ProviderChangedFile, ProviderReviewComment, ReviewAnchor } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  saveReviewDraft: vi.fn(),
  resolveReviewTabRepository: vi.fn().mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } }),
  deleteDraftComment: vi.fn(),
  discardReviewDraft: vi.fn(),
  submitReviewDraft: vi.fn(),
  confirmReviewDraftSubmission: vi.fn(),
  reopenUnconfirmedReviewDraft: vi.fn(),
  computeAnchorContextHash: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))


const NGG_341_344_PENDING_CONTEXT_HASH = 'ngg-341-344-pending-context-hash'

const files: ProviderChangedFile[] = [
  { path: 'src/a.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false, patch: '@@ -1,1 +1,1 @@\n-old\n+new\n' },
  { path: 'src/b.ts', previousPath: null, kind: 'added', additions: 2, deletions: 0, binary: false, patch: '@@ -0,0 +1,2 @@\n+first\n+second\n@@ -9,1 +10,1 @@\n-third\n+fourth\n' },
]

let storage: Map<string, string>

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
  storage = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: vi.fn((key: string) => storage.get(key) ?? null),
    setItem: vi.fn((key: string, value: string) => { storage.set(key, value) }),
  })
})

const singleLineFile: ProviderChangedFile[] = [
  { path: 'src/single.ts', previousPath: null, kind: 'added', additions: 1, deletions: 0, binary: false, patch: '@@ -0,0 +1,1 @@\n+only line\n' },
]

const anchorBaseOid = 'a'.repeat(40)
const anchorHeadOid = 'b'.repeat(40)
const renamedFile: ProviderChangedFile[] = [
  { path: 'src/unrelated.ts', previousPath: null, kind: 'added', additions: 1, deletions: 0, binary: false, patch: '@@ -0,0 +1,1 @@\n+unrelated\n' },
  { path: 'src/new-name.ts', previousPath: 'src/old-name.ts', kind: 'renamed', additions: 2, deletions: 2, binary: false, patch: '@@ -4,2 +4,2 @@\n-old one\n-old two\n+new one\n+new two\n' },
]


function seedDraftRecord(id: string): void {
  vi.spyOn(useReviewDraftsStore(), 'resolveAnchorContextHash').mockResolvedValue(NGG_341_344_PENDING_CONTEXT_HASH)
  useReviewDraftsStore().records[id] = {
    context: { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 1 },
    localRepositoryId: 'ngg-341-pending-local-repo-id',
    repoPath: null,
    pullRequestId: 'pr-1',
    draft: null,
    syncState: 'unsynced',
    error: null,
    submitting: false,
    submitError: null,
    receipt: null,
    persistedCommentIds: {},
    saveGeneration: 0,
  } satisfies ReviewDraftTabState
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('GcPrDiffViewer', () => {
  it('reveals and marks an old-side renamed range without selecting an unrelated file', async () => {
    useReviewDiffPreferencesStore().setMode('split')
    const anchor: ReviewAnchor = { filePath: 'src/old-name.ts', side: 'old', lineStart: 4, lineEnd: 5, baseOid: anchorBaseOid, headOid: anchorHeadOid, contextHash: 'c'.repeat(64), targetHash: 'd'.repeat(64) }
    const wrapper = mount(GcPrDiffViewer, { props: { files: renamedFile, selectedPath: anchor.filePath, selectedAnchor: anchor, baseOid: anchorBaseOid, headOid: anchorHeadOid } })
    await flushPromises()
    expect(wrapper.text()).toContain('src/old-name.ts → src/new-name.ts')
    expect(wrapper.findAll('.review-anchor-line')).toHaveLength(2)
  })

  it('does not reveal or mark an anchor from a stale comparison', async () => {
    const anchor: ReviewAnchor = { filePath: 'src/single.ts', side: 'new', lineStart: 1, lineEnd: 1, baseOid: 'c'.repeat(40), headOid: anchorHeadOid, contextHash: 'c'.repeat(64), targetHash: 'd'.repeat(64) }
    const wrapper = mount(GcPrDiffViewer, { props: { files: singleLineFile, selectedPath: anchor.filePath, selectedAnchor: anchor, baseOid: anchorBaseOid, headOid: anchorHeadOid } })
    await flushPromises()
    expect(wrapper.findAll('.review-anchor-line')).toHaveLength(0)
  })

  it('marks a new-side range in a unified hunk', async () => {
    const anchor: ReviewAnchor = { filePath: 'src/b.ts', side: 'new', lineStart: 1, lineEnd: 2, baseOid: anchorBaseOid, headOid: anchorHeadOid, contextHash: 'c'.repeat(64), targetHash: 'd'.repeat(64) }
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: anchor.filePath, selectedAnchor: anchor, baseOid: anchorBaseOid, headOid: anchorHeadOid } })
    await flushPromises()
    expect(wrapper.findAll('.review-anchor-line')).toHaveLength(2)
  })

  it('persists the view-mode toggle across a remount via the shared preferences store', async () => {
    const first = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const splitOption = REVIEW_DIFF_MODE_OPTIONS.find(option => option.value === 'split')!
    const splitButton = first.findAll('button').find(button => button.text() === splitOption.label)!
    await splitButton.trigger('click')
    expect(useReviewDiffPreferencesStore().mode).toBe('split')
    first.unmount()

    setActivePinia(createPinia())
    const second = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    expect(useReviewDiffPreferencesStore().mode).toBe('split')
    expect(second.get(`[aria-pressed="true"]`).text()).toBe(splitOption.label)
    second.unmount()
  })

  it('navigates files via listbox arrow keys and emits the selected path', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const listbox = wrapper.get('[role="listbox"]')
    await listbox.trigger('keydown', { key: 'ArrowDown' })
    expect(wrapper.emitted('selectedPath')?.[0]).toEqual(['src/b.ts'])
    await listbox.trigger('keydown', { key: 'End' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    await listbox.trigger('keydown', { key: 'Home' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/a.ts'])
    wrapper.unmount()
  })

  it('navigates files via the previous/next toolbar buttons, wrapping at the ends', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const previous = wrapper.findAll('button').find(button => button.text() === REVIEW_DIFF_COPY.previousFile)!
    const next = wrapper.findAll('button').find(button => button.text() === REVIEW_DIFF_COPY.nextFile)!
    await next.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    await wrapper.setProps({ selectedPath: 'src/a.ts' })
    await previous.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    wrapper.unmount()
  })

  it('expands hunks by default and collapses a hunk via its details disclosure', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/b.ts' } })
    const details = wrapper.findAll('details')
    expect(details).toHaveLength(2)
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(2)
    const firstDetails = details[0]!
    firstDetails.element.open = false
    await firstDetails.trigger('toggle')
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(1)
    firstDetails.element.open = true
    await firstDetails.trigger('toggle')
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(2)
    wrapper.unmount()
  })

  it('never interprets provider-supplied patch content or file paths as HTML', () => {
    const hostile: ProviderChangedFile[] = [
      { path: '<script>document.title="owned"</script>.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 0, binary: false,
        patch: '@@ -1,1 +1,1 @@\n+<script>unsafe()</script>\n' },
    ]
    const wrapper = mount(GcPrDiffViewer, { props: { files: hostile, selectedPath: hostile[0]!.path } })
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.text()).toContain('<script>unsafe()</script>')
    expect(wrapper.text()).toContain('<script>document.title="owned"</script>.ts')
    wrapper.unmount()
  })

  it('shows the empty-files message when there are no changed files', () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files: [], selectedPath: null } })
    expect(wrapper.text()).toContain(REVIEW_DIFF_COPY.noFiles)
    expect(wrapper.text()).toContain(REVIEW_DIFF_COPY.selectFile)
  })

  it('adds a new line comment via the composer and stores it as a pending draft comment', async () => {
    seedDraftRecord('tab-1')
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.addComment)!
    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('nice catch')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()

    const draft = useReviewDraftsStore().records['tab-1']?.draft
    expect(draft?.comments).toHaveLength(1)
    expect(draft?.comments[0]?.body).toBe('nice catch')
    expect(draft?.comments[0]?.path).toBe('src/single.ts')
    expect(wrapper.text()).toContain(REVIEW_DRAFT_COPY.pending)
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('removes a pending draft comment without calling the delete IPC command before it is synced', async () => {
    seedDraftRecord('tab-1')
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.addComment)!
    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('temporary note')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()
    expect(useReviewDraftsStore().records['tab-1']?.draft?.comments).toHaveLength(1)

    const remove = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.cancel && button.classes().length === 0)!
    await remove.trigger('click')
    await flushPromises()

    expect(useReviewDraftsStore().records['tab-1']?.draft?.comments).toHaveLength(0)
    expect(commands.deleteDraftComment).not.toHaveBeenCalled()
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('expands a reply into a published thread as a new anchored draft comment', async () => {
    seedDraftRecord('tab-1')
    const published: ProviderReviewComment[] = [{
      id: 'c1', author: 'octocat', body: 'please fix', createdAt: '2024-01-01T00:00:00Z',
      path: 'src/b.ts', line: 10, headOid: 'b'.repeat(40), threadId: 'thread-1', resolved: false,
    }]
    const wrapper = mount(GcPrDiffViewer, {
      props: {
        files, selectedPath: 'src/b.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40),
        comments: published, prAuthor: 'author-user',
      },
    })
    const replyTrigger = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.reply)!
    await replyTrigger.trigger('click')
    await wrapper.get('textarea').setValue('will do')
    const replySave = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.reply).at(-1)!
    await replySave.trigger('click')
    await flushPromises()

    const draft = useReviewDraftsStore().records['tab-1']?.draft
    expect(draft?.comments).toHaveLength(1)
    expect(draft?.comments[0]?.body).toBe('will do')
    expect(draft?.comments[0]?.path).toBe('src/b.ts')
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('gates the composer with a stated reason when no local repository id resolves (NGG-232 current production behavior)', async () => {
    const MOCK_RESOLUTION_ERROR = 'not found'
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { message: MOCK_RESOLUTION_ERROR } })
    await useReviewDraftsStore().register('tab-1', { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 1 })
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    await flushPromises()
    expect(wrapper.text()).toContain(MOCK_RESOLUTION_ERROR)
    const addButton = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.addComment)!
    expect(addButton.attributes('disabled')).toBeDefined()
    await addButton.trigger('click')
    expect(wrapper.find('textarea').exists()).toBe(false)
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('refuses to save a line comment with a stated reason when the anchor context hash cannot be resolved (NGG-232 M4/M5)', async () => {
    useReviewDraftsStore().records['tab-1'] = {
      context: { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 1 },
      localRepositoryId: 'ngg-341-pending-local-repo-id',
      repoPath: null,
      pullRequestId: 'pr-1',
      draft: null,
      syncState: 'unsynced',
      error: null,
      submitting: false,
      submitError: null,
      receipt: null,
      persistedCommentIds: {},
      saveGeneration: 0,
    } satisfies ReviewDraftTabState
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.addComment)!
    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('nice catch')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()

    expect(useReviewDraftsStore().records['tab-1']?.draft?.comments ?? []).toHaveLength(0)
    expect(wrapper.text()).toContain(REVIEW_DRAFT_COPY.anchorUnavailable)
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('reports a distinct reason when the anchor check itself fails, instead of the structural "cannot anchor" copy (NGG-232 round3)', async () => {
    useReviewDraftsStore().records['tab-1'] = {
      context: { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 1 },
      localRepositoryId: 'ngg-341-pending-local-repo-id',
      repoPath: null,
      pullRequestId: 'pr-1',
      draft: null,
      syncState: 'unsynced',
      error: null,
      submitting: false,
      submitError: null,
      receipt: null,
      persistedCommentIds: {},
      saveGeneration: 0,
    } satisfies ReviewDraftTabState
    vi.spyOn(useReviewDraftsStore(), 'resolveAnchorContextHash').mockRejectedValue(new Error('backend unreachable'))
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.addComment)!
    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('nice catch')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()

    expect(useReviewDraftsStore().records['tab-1']?.draft?.comments ?? []).toHaveLength(0)
    expect(wrapper.text()).toContain(REVIEW_DRAFT_COPY.anchorCheckFailed)
    expect(wrapper.text()).not.toContain(REVIEW_DRAFT_COPY.anchorUnavailable)
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('edits an existing pending draft comment in place (NGG-232 L4 updateCommentBody wiring)', async () => {
    seedDraftRecord('tab-1')
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.addComment)!
    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('first draft')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()

    const editButton = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.editComment)!
    await editButton.trigger('click')
    await wrapper.get('textarea').setValue('revised body')
    const saveEdit = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.saveDraft).at(-1)!
    await saveEdit.trigger('click')

    const draft = useReviewDraftsStore().records['tab-1']?.draft
    expect(draft?.comments).toHaveLength(1)
    expect(draft?.comments[0]?.body).toBe('revised body')
    expect(wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.editComment)).toBeDefined()
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })
})
