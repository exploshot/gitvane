import { flushPromises, mount } from '@vue/test-utils'
import type { DOMWrapper, VueWrapper } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcPrDiffViewer from '@/components/organisms/GcPrDiffViewer.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcDiffHunk from '@/components/organisms/GcDiffHunk.vue'
import { REVIEW_DIFF_COPY, REVIEW_DIFF_STICKY_PX, REVIEW_FILE_PATH_TRUNCATE_LENGTH, REVIEW_OPEN_HUNK_LIMIT } from '@/constants/reviewDiff'
import { DIFF_LAYOUT_COPY, DIFF_LAYOUT_OPTIONS } from '@/constants/diffLayout'
import { REVIEW_FILE_TREE_COPY } from '@/constants/reviewFileTree'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { useSettingsStore } from '@/stores/settings'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { ReviewDraftTabState } from '@/stores/reviewDrafts'
import type { DiffFile, ProviderChangedFile, ProviderReviewComment, ReviewAnchor, ReviewDraftDto } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  saveAppSettings: vi.fn(),
  saveReviewDraft: vi.fn(),
  resolveReviewTabRepository: vi.fn().mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } }),
  deleteDraftComment: vi.fn(),
  discardReviewDraft: vi.fn(),
  submitReviewDraft: vi.fn(),
  confirmReviewDraftSubmission: vi.fn(),
  reopenUnconfirmedReviewDraft: vi.fn(),
  computeAnchorContextHash: vi.fn(),
  readImageBlob: vi.fn(),
  readReviewImageBlob: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))


const NGG_341_344_PENDING_CONTEXT_HASH = 'ngg-341-344-pending-context-hash'

const files: ProviderChangedFile[] = [
  { path: 'src/a.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false, patch: '@@ -1,1 +1,1 @@\n-old\n+new\n' },
  { path: 'src/b.ts', previousPath: null, kind: 'added', additions: 2, deletions: 0, binary: false, patch: '@@ -0,0 +1,2 @@\n+first\n+second\n@@ -9,1 +10,1 @@\n-third\n+fourth\n' },
]

let storage: Map<string, string>

const nestedPaths = [
  'src/components/GcOne.vue',
  'src/components/GcTwo.vue',
  'src/stores/one.ts',
  'docs/guide.md',
]
const nestedFiles: ProviderChangedFile[] = nestedPaths.map(path => (
  { path, previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false, patch: null }
))

function directoryNames(wrapper: VueWrapper): string[] {
  return wrapper.findAll('[data-directory-node]').map(row => row.attributes('data-directory-node') ?? '')
}

function listedTitles(wrapper: VueWrapper): string[] {
  return wrapper.findAll('[data-file-index]').map(row => row.attributes('title') ?? '')
}

function rowIdentifier(row: DOMWrapper<Element>): string {
  const directoryId = row.attributes('data-directory-node')
  return directoryId !== undefined ? directoryId : `file:${row.attributes('data-file-index') ?? ''}`
}

function renderedRowOrder(wrapper: VueWrapper): string[] {
  return wrapper.findAll('[role="treeitem"]').map(rowIdentifier)
}

function activeRowIdentifier(wrapper: VueWrapper): string {
  const active = wrapper.findAll('[role="treeitem"]').find(row => row.attributes('tabindex') === '0')
  if (active === undefined) throw new Error('no treeitem row is currently active')
  return rowIdentifier(active)
}

beforeEach(() => {
  vi.resetAllMocks()
  commands.saveAppSettings.mockResolvedValue({ status: 'ok', data: null })
  commands.readReviewImageBlob.mockResolvedValue({ status: 'ok', data: {
    kind: 'ready', mimeType: 'image/png', bytes: [137, 80, 78, 71, 13, 10, 26, 10], size: 8,
  } })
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
const contextFile: ProviderChangedFile[] = [
  { path: 'src/context.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false,
    patch: '@@ -1,2 +1,2 @@\n shared line\n-old line\n+new line\n' },
]

const anchorBaseOid = 'a'.repeat(40)
const anchorHeadOid = 'b'.repeat(40)
const persistedCommentId = 'comment-1'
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
    draftGeneration: 0,
    sessionDraft: null,
  } satisfies ReviewDraftTabState
}

function seedPersistedComment(id: string): void {
  seedDraftRecord(id)
  const record = useReviewDraftsStore().records[id]
  if (record === undefined) throw new Error('Review draft record was not seeded')
  record.syncState = 'saved'
  record.persistedCommentIds = { [persistedCommentId]: true }
  record.draft = {
    id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: 'ngg-341-pending-local-repo-id', worktreeId: null,
    baseOid: anchorBaseOid, headOid: anchorHeadOid, state: 'drafting', verdict: 'pending', body: '', updatedAt: 0,
    comments: [{
      id: persistedCommentId, reviewDraftId: 'draft-1', path: 'src/single.ts', side: 'new',
      lineStart: 1, lineEnd: 1, contextHash: 'c'.repeat(64), body: 'Persisted note',
      anchorHeadOid: anchorHeadOid, anchorState: 'fresh', updatedAt: 0,
    }],
  } satisfies ReviewDraftDto
}

async function expectPersistedRemoveFailure(expectedText: string): Promise<void> {
  const tabId = 'tab-1'
  seedPersistedComment(tabId)
  const wrapper = mount(GcPrDiffViewer, {
    props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: tabId,
      baseOid: anchorBaseOid, headOid: anchorHeadOid },
  })
  const removeButtons = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.removeDraftComment)
  expect(removeButtons.length).toBeGreaterThan(0)
  expect(removeButtons).toHaveLength(1)
  await removeButtons[0]!.trigger('click')
  await flushPromises()

  expect(commands.deleteDraftComment).toHaveBeenCalledTimes(1)
  expect(commands.deleteDraftComment).toHaveBeenCalledWith(persistedCommentId)
  const retainedComments = useReviewDraftsStore().records[tabId]?.draft?.comments
  expect(retainedComments?.length).toBeGreaterThan(0)
  expect(retainedComments).toHaveLength(1)
  const messages = useMessagesStore().items
  expect(messages.length).toBeGreaterThan(0)
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ key: `review-draft:remove-comment:${tabId}`, text: expectedText, count: 1 })
  wrapper.unmount()
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('GcPrDiffViewer', () => {
  it('keeps file actions out of the labeled file and hunk arrow groups', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const toolbar = wrapper.get('[role="toolbar"]')
    expect(toolbar.attributes('role')).toBe('toolbar')
    expect(toolbar.attributes('aria-label')).toBe(DIFF_LAYOUT_COPY.label)
    const fileGroup = toolbar.get(`[role="group"][aria-label="${REVIEW_DIFF_COPY.files}"]`)
    const hunkGroup = toolbar.get(`[role="group"][aria-label="${REVIEW_DIFF_COPY.hunks}"]`)
    for (const [group, label] of [
      [fileGroup, REVIEW_DIFF_COPY.previousFile], [fileGroup, REVIEW_DIFF_COPY.nextFile],
      [hunkGroup, REVIEW_DIFF_COPY.previousHunk], [hunkGroup, REVIEW_DIFF_COPY.nextHunk],
    ] as const) {
      const control = group.get(`[aria-label="${label}"]`)
      await control.trigger('focusin')
      expect(control.attributes('aria-describedby')).toBeDefined()
      await control.trigger('focusout')
    }
    expect(fileGroup.find(`[aria-label="${REVIEW_DIFF_COPY.fileActions}"]`).exists()).toBe(false)
    expect(toolbar.find(`[aria-label="${REVIEW_DIFF_COPY.fileActions}"]`).exists()).toBe(true)
    expect(toolbar.findAll('[data-ui="menu-button.trigger"]')).toHaveLength(1)
    wrapper.unmount()
  })

  it('fails the draft saving task when persistence rejects the save', async () => {
    seedDraftRecord('tab-1')
    const drafts = useReviewDraftsStore()
    drafts.records['tab-1']!.draft = {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: 'ngg-341-pending-local-repo-id', worktreeId: null,
      baseOid: anchorBaseOid, headOid: anchorHeadOid, state: 'drafting', verdict: 'pending',
      body: '', comments: [], updatedAt: 0,
    } satisfies ReviewDraftDto
    let finish!: (value: { status: 'error'; error: { code: 'store'; message: string } }) => void
    commands.saveReviewDraft.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const tasks = useBackgroundTasksStore()
    const fail = vi.spyOn(tasks, 'fail')
    const settle = vi.spyOn(tasks, 'settle')
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts',
      reviewTabId: 'tab-1', linkedRepositoryPath: '/path' } })
    const saving = drafts.saveDraftNow('tab-1')
    const taskId = tasks.tasks.find(task => task.subject === REVIEW_DRAFT_COPY.saving)?.id
    expect(taskId).toBeDefined()
    finish({ status: 'error', error: { code: 'store', message: 'Draft storage is full' } })
    await saving
    await flushPromises()
    expect(fail).toHaveBeenCalledWith(taskId, 'Draft storage is full', null, false, undefined, false, undefined)
    expect(settle).not.toHaveBeenCalledWith(taskId)
    expect(tasks.failures.some(failure => failure.message === 'Draft storage is full')).toBe(true)
    const failures = useMessagesStore().items.filter(item => item.text === 'Draft storage is full')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.identity.subject).toBe(JSON.stringify(['tab-1', 'save', 'draft-1']))
    expect(failures[0]?.action).toBeDefined()
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: drafts.records['tab-1']!.draft })
    expect(await drafts.saveDraftNow('tab-1')).toBe(true)
    expect(settle).toHaveBeenCalledTimes(1)
    expect(tasks.failures.some(failure => failure.message === 'Draft storage is full')).toBe(false)
    expect(useMessagesStore().items.filter(item => item.identity.subject === failures[0]?.identity.subject)).toHaveLength(0)
    wrapper.unmount()
  })

  it('reveals and marks an old-side renamed range without selecting an unrelated file', async () => {
    await useSettingsStore().setDiffLayout('split')
    const anchor: ReviewAnchor = { filePath: 'src/old-name.ts', side: 'old', lineStart: 4, lineEnd: 5, baseOid: anchorBaseOid, headOid: anchorHeadOid, contextHash: 'c'.repeat(64), targetHash: 'd'.repeat(64) }
    const wrapper = mount(GcPrDiffViewer, { props: { files: renamedFile, selectedPath: anchor.filePath, selectedAnchor: anchor, baseOid: anchorBaseOid, headOid: anchorHeadOid } })
    await flushPromises()
    const renamed = renamedFile[1]!
    const renamedLabel = REVIEW_FILE_TREE_COPY.renamedPath(renamed.path, renamed.previousPath!)
    expect(wrapper.text()).toContain(renamedLabel)
    expect(wrapper.get('.diff-file-header span').attributes('title')).toBe(renamedLabel)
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

  it('shares the diff layout across a remount', async () => {
    expect(files.length).toBeGreaterThan(0)
    const first = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const splitOption = DIFF_LAYOUT_OPTIONS.find(option => option.value === 'split')!
    const splitButton = first.findAll('button').find(button => button.text() === splitOption.label)!
    await splitButton.trigger('click')
    await flushPromises()
    expect(useSettingsStore().diffLayout).toBe('split')
    first.unmount()

    const second = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    expect(useSettingsStore().diffLayout).toBe('split')
    expect(second.get(`[aria-selected="true"]`).text()).toBe(splitOption.label)
    second.unmount()
  })

  it('navigates files via listbox arrow keys and emits the selected path', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const listbox = wrapper.get('[role="tree"]')
    await listbox.trigger('keydown', { key: 'ArrowDown' })
    expect(wrapper.emitted('selectedPath')?.[0]).toEqual(['src/b.ts'])
    await listbox.trigger('keydown', { key: 'End' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    await listbox.trigger('keydown', { key: 'Home' })
    expect(activeRowIdentifier(wrapper)).toBe('src')
    await listbox.trigger('keydown', { key: 'ArrowDown' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/a.ts'])
    wrapper.unmount()
  })

  it('keeps file and hunk shortcuts distinct in the focused files pane and toolbar', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    await wrapper.get('[data-ui="pr-diff-pane"]').trigger('keydown', { key: ']' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    await wrapper.setProps({ selectedPath: 'src/b.ts' })
    await wrapper.get(`button[aria-label="${REVIEW_DIFF_COPY.previousFile}"]`).trigger('keydown', { key: '[' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/a.ts'])
    const emittedBeforeHunkKey = wrapper.emitted('selectedPath')?.length
    await wrapper.get('[data-ui="pr-diff-pane"]').trigger('keydown', { key: ']', altKey: true })
    expect(wrapper.emitted('selectedPath')?.length).toBe(emittedBeforeHunkKey)
    wrapper.unmount()
  })

  it('keeps file shortcut characters editable in the inline comment composer', async () => {
    for (const key of ['[', ']']) {
      const tabId = `shortcut-${key}`
      seedDraftRecord(tabId)
      const selectedPath = key === '[' ? 'src/b.ts' : 'src/a.ts'
      const wrapper = mount(GcPrDiffViewer, {
        props: { files, selectedPath, reviewTabId: tabId, baseOid: anchorBaseOid, headOid: anchorHeadOid },
      })
      await wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, selectedPath)}"]`).trigger('click')
      const textarea = wrapper.get('textarea')
      await textarea.trigger('keydown', { key })
      await textarea.setValue(key)
      expect((wrapper.get('textarea').element as HTMLTextAreaElement).value).toBe(key)
      expect(wrapper.find('[data-ui="pr-comment-composer"]').exists()).toBe(true)
      expect(wrapper.emitted('selectedPath')).toBeUndefined()
      wrapper.unmount()
    }
  })

  it('focuses an earlier line composer when a later line has a published thread', async () => {
    seedDraftRecord('tab-1')
    const comments: ProviderReviewComment[] = [{
      id: 'later-comment', author: 'octocat', body: 'already reviewed', createdAt: '2024-01-01T00:00:00Z',
      path: 'src/b.ts', line: 2, headOid: anchorHeadOid, threadId: 'later-thread', resolved: false,
    }]
    const wrapper = mount(GcPrDiffViewer, {
      attachTo: document.body,
      props: {
        files, selectedPath: 'src/b.ts', reviewTabId: 'tab-1', baseOid: anchorBaseOid,
        headOid: anchorHeadOid, comments,
      },
    })

    await wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/b.ts')}"]`).trigger('click')

    expect(document.activeElement).toBe(wrapper.get('textarea').element)
    wrapper.unmount()
  })

  it('matches macOS Option bracket hunk shortcuts by physical key code', async () => {
    const wrapper = mount(GcPrDiffViewer, {
      attachTo: document.body,
      props: { files, selectedPath: 'src/b.ts' },
    })
    const previous = wrapper.get(`button[aria-label="${REVIEW_DIFF_COPY.previousHunk}"]`)
    const next = wrapper.get(`button[aria-label="${REVIEW_DIFF_COPY.nextHunk}"]`)
    const summaries = wrapper.findAll('.diff-hunk-summary')

    await next.trigger('keydown', { key: '‘', code: 'BracketRight', altKey: true })
    expect(document.activeElement).toBe(summaries[1]?.element)
    await previous.trigger('keydown', { key: '“', code: 'BracketLeft', altKey: true })
    expect(document.activeElement).toBe(summaries[0]?.element)
    wrapper.unmount()
  })

  it('expands a collapsed directory on ArrowRight and descends to its first child on a second press', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files: nestedFiles, selectedPath: nestedPaths[0] } })
    const listbox = wrapper.get('[role="tree"]')
    const target = wrapper.get('[data-directory-node="src/components"]')
    await target.trigger('click')
    expect(target.attributes('aria-expanded')).toBe('false')
    expect(activeRowIdentifier(wrapper)).toBe('src/components')

    await listbox.trigger('keydown', { key: 'ArrowRight' })
    expect(target.attributes('aria-expanded')).toBe('true')
    expect(activeRowIdentifier(wrapper)).toBe('src/components')

    await listbox.trigger('keydown', { key: 'ArrowRight' })
    expect(activeRowIdentifier(wrapper)).toBe('file:0')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/components/GcOne.vue'])
    wrapper.unmount()
  })

  it('collapses an expanded directory on ArrowLeft and moves a file to its parent directory', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files: nestedFiles, selectedPath: 'src/components/GcOne.vue' } })
    const listbox = wrapper.get('[role="tree"]')
    expect(activeRowIdentifier(wrapper)).toBe('file:0')

    await listbox.trigger('keydown', { key: 'ArrowLeft' })
    expect(activeRowIdentifier(wrapper)).toBe('src/components')

    await listbox.trigger('keydown', { key: 'ArrowLeft' })
    expect(wrapper.get('[data-directory-node="src/components"]').attributes('aria-expanded')).toBe('false')
    expect(activeRowIdentifier(wrapper)).toBe('src/components')
    wrapper.unmount()
  })

  it('moves keyboard focus to a directory whose path contains a quote', async () => {
    vi.stubGlobal('CSS', { escape: (value: string) => value.replaceAll('"', '\\"') })
    const quotedPath = 'dir"quoted/file.ts'
    const quotedFiles: ProviderChangedFile[] = [
      { path: quotedPath, previousPath: null, kind: 'added', additions: 1, deletions: 0, binary: false, patch: null },
    ]
    const wrapper = mount(GcPrDiffViewer, {
      attachTo: document.body,
      props: { files: quotedFiles, selectedPath: quotedPath },
    })

    await wrapper.get('[role="tree"]').trigger('keydown', { key: 'ArrowLeft' })

    const directoryRow = wrapper.findAll('[data-directory-node]')
      .find(row => row.attributes('data-directory-node') === 'dir"quoted')
    if (directoryRow === undefined) throw new Error('Quoted directory row was not rendered')
    expect(document.activeElement).toBe(directoryRow.element)
    wrapper.unmount()
  })

  it('traverses directory rows and file rows on ArrowDown in the rendered row order', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files: nestedFiles, selectedPath: nestedPaths[0] } })
    const expectedOrder = renderedRowOrder(wrapper)
    const directoryRowCount = directoryNames(wrapper).length
    const fileRowCount = listedTitles(wrapper).length
    expect(directoryRowCount).toBeGreaterThan(1)
    expect(fileRowCount).toBeGreaterThan(1)
    expect(expectedOrder).toHaveLength(directoryRowCount + fileRowCount)

    const listbox = wrapper.get('[role="tree"]')
    await listbox.trigger('keydown', { key: 'Home' })
    const visited = [activeRowIdentifier(wrapper)]
    for (let step = 1; step < expectedOrder.length; step += 1) {
      await listbox.trigger('keydown', { key: 'ArrowDown' })
      visited.push(activeRowIdentifier(wrapper))
    }
    expect(visited).toEqual(expectedOrder)
    wrapper.unmount()
  })

  it('selects a file with Enter while a review stack scope is active', async () => {
    const stackScope = { title: 'Storage route', paths: ['docs/guide.md', 'src/stores/one.ts'] }
    const wrapper = mount(GcPrDiffViewer, { props: { files: nestedFiles, selectedPath: 'docs/guide.md', stackScope } })
    const listbox = wrapper.get('[role="tree"]')
    await listbox.trigger('keydown', { key: 'Enter' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['docs/guide.md'])
    wrapper.unmount()
  })

  it('navigates files via the previous/next toolbar buttons, wrapping at the ends', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const previous = wrapper.get(`button[aria-label="${REVIEW_DIFF_COPY.previousFile}"]`)
    const next = wrapper.get(`button[aria-label="${REVIEW_DIFF_COPY.nextFile}"]`)
    expect(wrapper.findAllComponents(GcIconButton)).toHaveLength(4)
    const tooltipText = wrapper.findAllComponents(GcTooltip).map(tooltip => tooltip.props('text'))
    expect(tooltipText).toContain(REVIEW_DIFF_COPY.navigationTooltip(REVIEW_DIFF_COPY.previousFile, REVIEW_DIFF_COPY.previousFileShortcut))
    expect(tooltipText).toContain(REVIEW_DIFF_COPY.navigationTooltip(REVIEW_DIFF_COPY.nextHunk, REVIEW_DIFF_COPY.nextHunkShortcut))
    await next.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    await wrapper.setProps({ selectedPath: 'src/a.ts' })
    await previous.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    wrapper.unmount()
  })

  it('renders added and deleted files as unified while split mode remains active', () => {
    useSettingsStore().settings.diffLayout = 'split'
    const changed: ProviderChangedFile[] = [
      ...files,
      { path: 'src/removed.ts', previousPath: null, kind: 'deleted', additions: 0, deletions: 1, binary: false, patch: '@@ -1,1 +0,0 @@\n-old\n' },
      { path: 'src/removed-alias.ts', previousPath: null, kind: 'removed', additions: 0, deletions: 1, binary: false, patch: '@@ -1,1 +0,0 @@\n-old\n' },
    ]
    const wrapper = mount(GcPrDiffViewer, { props: { files: changed, selectedPath: 'src/b.ts' } })
    expect(wrapper.findComponent(GcDiffHunk).props('mode')).toBe('unified')
    wrapper.unmount()
    const deleted = mount(GcPrDiffViewer, { props: { files: changed, selectedPath: 'src/removed.ts' } })
    expect(deleted.findComponent(GcDiffHunk).props('mode')).toBe('unified')
    deleted.unmount()
    const removed = mount(GcPrDiffViewer, { props: { files: changed, selectedPath: 'src/removed-alias.ts' } })
    expect(removed.findComponent(GcDiffHunk).props('mode')).toBe('unified')
    removed.unmount()
    const modified = mount(GcPrDiffViewer, { props: { files: changed, selectedPath: 'src/a.ts' } })
    expect(modified.findComponent(GcDiffHunk).props('mode')).toBe('split')
    modified.unmount()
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

  it('uses the file diff pane as the only vertical scroll owner', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/b.ts' } })
    await wrapper.vm.$nextTick()
    const hunks = wrapper.findAllComponents(GcDiffHunk)
    expect(hunks.length).toBeGreaterThan(0)
    const pane = wrapper.get('[data-ui="pr-diff-pane"]').element
    for (const hunk of hunks) {
      expect(hunk.props('bounded')).toBe(false)
      expect(hunk.props('scrollContainer')).toBe(pane)
      const viewport = hunk.get('.diff-viewport')
      expect(viewport.classes()).toContain('external')
      expect(viewport.classes()).not.toContain('bounded')
      expect(viewport.attributes('style')).not.toContain('max-height')
    }
    wrapper.unmount()
  })

  it('loads a missing provider patch from the linked repository diff', async () => {
    const localFile: DiffFile = {
      context: null,
      contextUnavailableReason: null,
      oldPath: 'src/local.ts',
      newPath: 'src/local.ts',
      status: 'modified',
      binary: false,
      hunks: [{ selection: null, header: '@@ -1 +1 @@', oldStart: 1, oldLines: 1, newStart: 1, newLines: 1,
        lines: [
          { origin: 'deletion', oldLineno: 1, newLineno: null, content: 'old', rawContent: [] },
          { origin: 'addition', oldLineno: null, newLineno: 1, content: 'new', rawContent: [] },
        ] }],
    }
    const getLinkedRepositoryDiff = vi.spyOn(useReviewTabsStore(), 'getLinkedRepositoryDiff').mockResolvedValue({ status: 'ok', data: localFile })
    const wrapper = mount(GcPrDiffViewer, { props: {
      files: [{ path: 'src/local.ts', previousPath: null, kind: 'modified', additions: null, deletions: null, binary: null, patch: null }],
      selectedPath: 'src/local.ts', linkedRepositoryPath: '/linked', linkedMergeBaseOid: 'c'.repeat(40),
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40),
    } })

    await flushPromises()

    expect(getLinkedRepositoryDiff).toHaveBeenCalledWith('/linked', 'c'.repeat(40), 'b'.repeat(40), 'src/local.ts')
    expect(wrapper.findComponent(GcDiffHunk).exists()).toBe(true)
    expect(wrapper.text()).not.toContain(REVIEW_DIFF_COPY.patchUnavailable)
    wrapper.unmount()
  })

  it('loads a PR image from a managed repository without a linked path', async () => {
    const baseOid = 'a'.repeat(40)
    const headOid = 'b'.repeat(40)
    const oldOid = 'c'.repeat(40)
    const newOid = 'd'.repeat(40)
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const imageFile: DiffFile = { context: null, contextUnavailableReason: null,
      oldPath: 'image.png', newPath: 'image.png', status: 'modified', binary: true,
      oldBlob: { oid: oldOid, bytes: 8 }, newBlob: { oid: newOid, bytes: 8 }, hunks: [] }
    const imageFiles: ProviderChangedFile[] = [{ path: 'image.png', previousPath: null,
      kind: 'modified', additions: null, deletions: null, binary: true, patch: null }]
    const getReviewImageDiff = vi.spyOn(useReviewTabsStore(), 'getReviewImageDiff')
      .mockResolvedValue({ status: 'ok', data: imageFile })
    const wrapper = mount(GcPrDiffViewer, { props: {
      files: imageFiles,
      selectedPath: 'image.png', review, baseOid, headOid,
    } })
    await flushPromises()
    expect(imageFiles.length).toBeGreaterThan(0)
    expect(getReviewImageDiff).toHaveBeenCalledWith(review, baseOid, headOid, 'image.png', null)
    expect(wrapper.findAll('[data-image-comparison]')).toHaveLength(1)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(commands.readReviewImageBlob).toHaveBeenCalledTimes(2)
    expect(commands.readReviewImageBlob).toHaveBeenCalledWith(review, baseOid, headOid, oldOid)
    expect(commands.readReviewImageBlob).toHaveBeenCalledWith(review, baseOid, headOid, newOid)
    wrapper.unmount()
  })

  it('previews a provider image with patch hunks', async () => {
    const baseOid = 'a'.repeat(40)
    const headOid = 'b'.repeat(40)
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const path = 'image.png'
    const imageFile: DiffFile = { context: null, contextUnavailableReason: null,
      oldPath: path, newPath: path, status: 'modified', binary: false,
      oldBlob: { oid: 'c'.repeat(40), bytes: 8 }, newBlob: { oid: 'd'.repeat(40), bytes: 8 },
      hunks: [{ selection: null, header: '@@ -1 +1 @@', oldStart: 1, oldLines: 1,
        newStart: 1, newLines: 1, lines: [] }] }
    const imageFiles: ProviderChangedFile[] = [{ path, previousPath: null,
      kind: 'modified', additions: 1, deletions: 1, binary: false,
      patch: '@@ -1 +1 @@\n-before\n+after\n' }]
    const getReviewImageDiff = vi.spyOn(useReviewTabsStore(), 'getReviewImageDiff')
      .mockResolvedValue({ status: 'ok', data: imageFile })
    const wrapper = mount(GcPrDiffViewer, { props: { files: imageFiles, selectedPath: path,
      review, baseOid, headOid } })
    await flushPromises()
    expect(imageFiles.length).toBeGreaterThan(0)
    expect(imageFile.hunks.length).toBeGreaterThan(0)
    expect(getReviewImageDiff).toHaveBeenCalledWith(review, baseOid, headOid, path, null)
    expect(wrapper.findAll('[data-image-comparison]')).toHaveLength(1)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(0)
    wrapper.unmount()
  })

  it('uses the managed Before source when a linked merge base is absent', async () => {
    const baseOid = 'a'.repeat(40)
    const headOid = 'b'.repeat(40)
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const imageFile: DiffFile = { context: null, contextUnavailableReason: null,
      oldPath: 'image.png', newPath: 'image.png', status: 'modified', binary: true,
      oldBlob: { oid: 'c'.repeat(40), bytes: 8 }, newBlob: { oid: 'd'.repeat(40), bytes: 8 }, hunks: [] }
    const imageFiles: ProviderChangedFile[] = [{ path: 'image.png', previousPath: null,
      kind: 'modified', additions: null, deletions: null, binary: true, patch: null }]
    const linked = vi.spyOn(useReviewTabsStore(), 'getLinkedRepositoryDiff')
    const managed = vi.spyOn(useReviewTabsStore(), 'getReviewImageDiff')
      .mockResolvedValue({ status: 'ok', data: imageFile })
    const wrapper = mount(GcPrDiffViewer, { props: { files: imageFiles, selectedPath: 'image.png',
      linkedRepositoryPath: '/linked', linkedMergeBaseOid: null, review, baseOid, headOid } })
    await flushPromises()
    expect(imageFiles.length).toBeGreaterThan(0)
    expect(linked).not.toHaveBeenCalled()
    expect(managed).toHaveBeenCalledWith(review, baseOid, headOid, 'image.png', null)
    expect(commands.readReviewImageBlob).toHaveBeenCalledWith(review, baseOid, headOid, 'c'.repeat(40))
    expect(commands.readImageBlob).not.toHaveBeenCalled()
    expect(wrapper.findAll('img')).toHaveLength(2)
    wrapper.unmount()
  })

  it('recovers binary byte sizes when provider and linked base revisions are absent', async () => {
    const headOid = 'b'.repeat(40)
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const binaryFiles: ProviderChangedFile[] = [{ path: 'archive.bin', previousPath: null,
      kind: 'modified', additions: null, deletions: null, binary: true, patch: null }]
    const binaryFile: DiffFile = { context: null, contextUnavailableReason: null,
      oldPath: 'archive.bin', newPath: 'archive.bin', status: 'modified', binary: true,
      oldBlob: { oid: 'c'.repeat(40), bytes: 8 }, newBlob: { oid: 'd'.repeat(40), bytes: 12 }, hunks: [] }
    const getReviewImageDiff = vi.spyOn(useReviewTabsStore(), 'getReviewImageDiff')
      .mockResolvedValue({ status: 'ok', data: binaryFile })
    const wrapper = mount(GcPrDiffViewer, { props: { files: binaryFiles,
      selectedPath: 'archive.bin', review, baseOid: null, linkedMergeBaseOid: null, headOid } })
    await flushPromises()
    expect(binaryFiles.length).toBeGreaterThan(0)
    expect(getReviewImageDiff).toHaveBeenCalledWith(review, null, headOid, 'archive.bin', null)
    expect(wrapper.findAll('[data-diff-binary]')).toHaveLength(1)
    expect(wrapper.text()).toContain('8 B → 12 B')
    wrapper.unmount()
  })

  it('loads a PR image from the managed repository when the linked checkout lacks the head', async () => {
    const baseOid = 'a'.repeat(40)
    const headOid = 'b'.repeat(40)
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const imageFile: DiffFile = { context: null, contextUnavailableReason: null,
      oldPath: 'image.png', newPath: 'image.png', status: 'modified', binary: true,
      oldBlob: { oid: 'c'.repeat(40), bytes: 8 }, newBlob: { oid: 'd'.repeat(40), bytes: 8 }, hunks: [] }
    const imageFiles: ProviderChangedFile[] = [{ path: 'image.png', previousPath: null,
      kind: 'modified', additions: null, deletions: null, binary: true, patch: null }]
    const getLinkedRepositoryDiff = vi.spyOn(useReviewTabsStore(), 'getLinkedRepositoryDiff')
      .mockRejectedValue(new Error('head unavailable'))
    const getReviewImageDiff = vi.spyOn(useReviewTabsStore(), 'getReviewImageDiff')
      .mockResolvedValue({ status: 'ok', data: imageFile })
    const wrapper = mount(GcPrDiffViewer, { props: { files: imageFiles,
      selectedPath: 'image.png', linkedRepositoryPath: '/linked', linkedMergeBaseOid: 'e'.repeat(40),
      review, baseOid, headOid } })
    await flushPromises()
    expect(imageFiles.length).toBeGreaterThan(0)
    expect(getLinkedRepositoryDiff).toHaveBeenCalledTimes(1)
    expect(getReviewImageDiff).toHaveBeenCalledWith(review, baseOid, headOid, 'image.png', null)
    expect(wrapper.findAll('[data-image-comparison]')).toHaveLength(1)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(commands.readReviewImageBlob).toHaveBeenCalledTimes(2)
    wrapper.unmount()
  })

  it.each(['png', 'svg'])('renders provider text hunks for a text file named %s', async extension => {
    const namedImage: ProviderChangedFile[] = [{ path: `notes.${extension}`, previousPath: null,
      kind: 'modified', additions: 1, deletions: 1, binary: false,
      patch: '@@ -1 +1 @@\n-before\n+after\n' }]
    const wrapper = mount(GcPrDiffViewer, { props: { files: namedImage, selectedPath: `notes.${extension}` } })
    await flushPromises()
    expect(namedImage.length).toBeGreaterThan(0)
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(1)
    expect(wrapper.findAll('[data-image-comparison]')).toHaveLength(0)
    wrapper.unmount()
  })

  it('opens no hunk for a skim file and caps a secondary file at the open-hunk limit', async () => {
    const hunkCount = REVIEW_OPEN_HUNK_LIMIT + 3
    const patch = Array.from({ length: hunkCount }, (_, index) => `@@ -${index * 10 + 1},1 +${index * 10 + 1},1 @@\n-old ${index}\n+new ${index}\n`).join('')
    const manyHunks: ProviderChangedFile[] = [
      { path: 'src/many.ts', previousPath: null, kind: 'modified', additions: hunkCount, deletions: hunkCount, binary: false, patch },
    ]

    const skim = mount(GcPrDiffViewer, { props: { files: manyHunks, selectedPath: 'src/many.ts', priorityByPath: { 'src/many.ts': 'skim' } } })
    await flushPromises()
    expect(skim.findAll('details')).toHaveLength(hunkCount)
    expect(hunkCount).toBeGreaterThan(REVIEW_OPEN_HUNK_LIMIT)
    expect(skim.findAllComponents(GcDiffHunk)).toHaveLength(0)
    skim.unmount()

    const secondary = mount(GcPrDiffViewer, { props: { files: manyHunks, selectedPath: 'src/many.ts', priorityByPath: { 'src/many.ts': 'secondary' } } })
    await flushPromises()
    expect(secondary.findAllComponents(GcDiffHunk)).toHaveLength(REVIEW_OPEN_HUNK_LIMIT)
    secondary.unmount()

    const primary = mount(GcPrDiffViewer, { props: { files: manyHunks, selectedPath: 'src/many.ts', priorityByPath: { 'src/many.ts': 'primary' } } })
    await flushPromises()
    expect(primary.findAllComponents(GcDiffHunk)).toHaveLength(hunkCount)
    primary.unmount()
  })

  it('shows exactly one header per hunk and stacks the file and hunk sticky layers at distinct offsets', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/b.ts' } })
    await flushPromises()
    const summaries = wrapper.findAll('.diff-hunk-summary')
    expect(summaries.length).toBeGreaterThan(1)
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(summaries.length)
    expect(wrapper.findAll('[data-diff-sticky]')).toHaveLength(0)
    const headers = wrapper.findAll('.hunk-header h3')
    expect(headers).toHaveLength(summaries.length)
    expect(summaries.map((summary) => summary.text())).toEqual(
      summaries.map((_summary, index) => REVIEW_DIFF_COPY.hunkSummary(index + 1, summaries.length)),
    )
    const pane = wrapper.get('[data-ui="pr-diff-pane"]')
    expect(pane.attributes('style')).toContain(`--diff-file-header-height: ${REVIEW_DIFF_STICKY_PX.fileHeader}px`)
    expect(pane.attributes('style')).toContain(`--diff-hunk-summary-height: ${REVIEW_DIFF_STICKY_PX.hunkSummary}px`)
    expect(REVIEW_DIFF_STICKY_PX.fileHeader).toBeGreaterThan(0)
    expect(wrapper.findAll('details.overflow-hidden')).toHaveLength(0)
    wrapper.unmount()
  })

  it('renders each hunk range once, in the header, never duplicated in the summary', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/b.ts' } })
    await flushPromises()
    const headers = wrapper.findAll('.hunk-header h3')
    expect(headers.length).toBeGreaterThan(0)
    for (const header of headers) {
      expect(wrapper.text().split(header.text())).toHaveLength(2)
    }
    for (const summary of wrapper.findAll('.diff-hunk-summary')) {
      expect(summary.text()).not.toContain('@@')
    }
    wrapper.unmount()
  })

  it('expands and collapses every hunk from the file header bulk control', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/b.ts' } })
    await flushPromises()
    const total = wrapper.findAll('details').length
    expect(total).toBeGreaterThan(1)
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(total)
    const bulk = wrapper.get('.diff-hunk-bulk')
    expect(bulk.text()).toBe(REVIEW_DIFF_COPY.collapseAllHunks)
    await bulk.trigger('click')
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(0)
    expect(wrapper.get('.diff-hunk-bulk').text()).toBe(REVIEW_DIFF_COPY.collapsedHunks(total))
    await wrapper.get('.diff-hunk-bulk').trigger('click')
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(total)
    wrapper.unmount()
  })

  it('never interprets provider-supplied patch content or file paths as HTML', () => {
    const hostile: ProviderChangedFile[] = [
      { path: '<script>document.title="owned"</script>.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false,
        patch: '@@ -1,1 +1,1 @@\n-previous\n+<script>unsafe()</script>\n' },
    ]
    const wrapper = mount(GcPrDiffViewer, { props: { files: hostile, selectedPath: hostile[0]!.path } })
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.text()).toContain('<script>unsafe()</script>')
    expect(wrapper.text()).toContain('<script>document.title="owned"</script>.ts')
    wrapper.unmount()
  })

  it('shows the empty-files message when there are no changed files', () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files: [], selectedPath: null, expectedFileCount: 0 } })
    expect(wrapper.text()).toContain(REVIEW_DIFF_COPY.noFiles)
    expect(wrapper.text()).toContain(REVIEW_DIFF_COPY.selectFile)
  })

  it('does not report no changed files for an unknown total or a failed empty page', () => {
    const unknown = mount(GcPrDiffViewer, { props: { files: [], selectedPath: null, expectedFileCount: null } })
    const failed = mount(GcPrDiffViewer, { props: { files: [], selectedPath: null, expectedFileCount: 0, filesPageError: 'Provider failed.' } })

    expect(unknown.text()).not.toContain(REVIEW_DIFF_COPY.noFiles)
    expect(failed.text()).not.toContain(REVIEW_DIFF_COPY.noFiles)
    unknown.unmount()
    failed.unmount()
  })

  it('keeps truncated file state visible in the tree header without inline loading text', () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts', filesTruncated: 145 } })

    expect(wrapper.text()).toContain('145 files not shown')
    expect(wrapper.text()).not.toContain('Loading…')
    wrapper.unmount()
  })

  it('keeps file auto-paging out of the inline PR view', () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts', filesAutoPaging: true } })

    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.findAll('button').some(button => button.text() === 'Load more')).toBe(false)
    wrapper.unmount()
  })

  it('windows a large file list to a bounded number of DOM rows instead of mounting every file', () => {
    const manyFiles: ProviderChangedFile[] = Array.from({ length: 625 }, (_, index) => (
      { path: `src/generated/file_${index}.ts`, previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false, patch: null }
    ))
    expect(manyFiles.length).toBeGreaterThanOrEqual(625)
    const wrapper = mount(GcPrDiffViewer, { props: { files: manyFiles, selectedPath: manyFiles[0]!.path } })

    const rendered = wrapper.findAll('[data-file-index]')
    expect(rendered.length).toBeGreaterThan(0)
    expect(rendered.length).toBeLessThan(100)
    wrapper.unmount()
  })

  it('shows a deep path as a legible leaf name under a truncated directory row, keeping the full path in the title', () => {
    const longPath = 'src/very/deeply/nested/package/module/tests/fixtures/test_guard_hooks.py'
    const leafName = longPath.slice(longPath.lastIndexOf('/') + 1)
    const directoryName = longPath.slice(0, longPath.lastIndexOf('/'))
    const longFile: ProviderChangedFile[] = [
      { path: longPath, previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false, patch: null },
    ]
    const wrapper = mount(GcPrDiffViewer, { props: { files: longFile, selectedPath: longPath } })

    const row = wrapper.get('[data-file-index="0"]')
    expect(row.attributes('title')).toBe(longPath)
    expect(row.text()).toContain(leafName)
    expect(row.text()).not.toContain(directoryName)

    const directory = wrapper.get(`[data-directory-node="${directoryName}"]`)
    expect(directoryName.length).toBeGreaterThan(REVIEW_FILE_PATH_TRUNCATE_LENGTH)
    expect(directory.attributes('title')).toBe(directoryName)
    expect(directory.text()).not.toContain(directoryName)
    expect(directory.text()).toContain(REVIEW_FILE_TREE_COPY.directoryCount(longFile.length))
    wrapper.unmount()
  })

  it('adds a new line comment via the composer and stores it as a pending draft comment', async () => {
    seedDraftRecord('tab-1')
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/single.ts')}"]`)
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
    expect(wrapper.findAll('[data-ui="status-pill"]').some(pill => pill.text() === REVIEW_DRAFT_COPY.pending)).toBe(true)
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('opens the split old-side gutter affordance with keyboard focus and preserves its anchor', async () => {
    seedDraftRecord('tab-1')
    await useSettingsStore().setDiffLayout('split')
    const wrapper = mount(GcPrDiffViewer, {
      attachTo: document.body,
      props: { files, selectedPath: 'src/a.ts', reviewTabId: 'tab-1', baseOid: anchorBaseOid, headOid: anchorHeadOid },
    })
    await flushPromises()
    const affordances = wrapper.findAll('.line-comment-affordance')
    expect(affordances).toHaveLength(2)
    const oldSide = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('old', 1, 'src/a.ts')}"]`)
    const oldSideElement = oldSide.element as HTMLElement
    oldSideElement.focus()
    expect(document.activeElement).toBe(oldSideElement)
    await oldSide.trigger('click')
    await wrapper.get('textarea').setValue('old side note')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()

    const comment = useReviewDraftsStore().records['tab-1']?.draft?.comments[0]
    expect(comment).toMatchObject({ path: 'src/a.ts', side: 'old', lineStart: 1, lineEnd: 1, body: 'old side note' })
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('expands the active hunk for an inline composer and restores its trigger focus on cancel', async () => {
    seedDraftRecord('tab-1')
    const wrapper = mount(GcPrDiffViewer, {
      attachTo: document.body,
      props: { files, selectedPath: 'src/a.ts', reviewTabId: 'tab-1', baseOid: anchorBaseOid, headOid: anchorHeadOid },
    })
    const trigger = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/a.ts')}"]`)
    const triggerElement = trigger.element as HTMLElement
    triggerElement.focus()
    await trigger.trigger('click')
    await flushPromises()

    const composer = wrapper.get('textarea')
    const viewport = composer.element.closest('.diff-viewport')
    expect(viewport?.classList.contains('bounded')).toBe(false)
    expect(document.activeElement).toBe(composer.element as HTMLTextAreaElement)
    await wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.cancel)!.trigger('click')
    await flushPromises()
    expect(document.activeElement).toBe(triggerElement)

    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('keep this note')
    await wrapper.setProps({ selectedPath: 'src/b.ts' })
    expect(wrapper.find('textarea').exists()).toBe(false)
    expect(useReviewDraftsStore().records['tab-1']?.draft).toBeNull()
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('removes a pending draft comment without calling the delete IPC command before it is synced', async () => {
    seedDraftRecord('tab-1')
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/single.ts')}"]`)
    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('temporary note')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()
    expect(useReviewDraftsStore().records['tab-1']?.draft?.comments).toHaveLength(1)

    const remove = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.removeDraftComment)!
    await remove.trigger('click')
    await flushPromises()

    expect(useReviewDraftsStore().records['tab-1']?.draft?.comments).toHaveLength(0)
    expect(commands.deleteDraftComment).not.toHaveBeenCalled()
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('publishes one message when persisted comment removal returns an IPC error', async () => {
    commands.deleteDraftComment.mockResolvedValue({ status: 'error', error: { code: 'storage', message: 'Deletion failed' } })
    await expectPersistedRemoveFailure('Deletion failed')
  })

  it('publishes one message when persisted comment removal returns false', async () => {
    commands.deleteDraftComment.mockResolvedValue({ status: 'ok', data: false })
    await expectPersistedRemoveFailure(REVIEW_DRAFT_COPY.deleteFailed)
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

  it('keeps an inline comment in session memory when no local repository resolves', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { message: 'not found' } })
    await useReviewDraftsStore().register('tab-1', { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 1 })
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    await flushPromises()
    const addButton = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/single.ts')}"]`)
    expect(addButton.attributes('disabled')).toBeUndefined()
    await addButton.trigger('click')
    await wrapper.get('textarea').setValue('session-only note')
    const save = wrapper.findAll('button').find(button => button.text() === REVIEW_DRAFT_COPY.addComment)!
    await save.trigger('click')
    await flushPromises()

    const store = useReviewDraftsStore()
    expect(store.records['tab-1']?.sessionDraft?.comments[0]).toMatchObject({
      path: 'src/single.ts', side: 'new', lineStart: 1, lineEnd: 1, body: 'session-only note',
    })
    expect(store.records['tab-1']?.draft).toBeNull()
    expect(store.timers['tab-1']).toBeUndefined()
    expect(commands.computeAnchorContextHash).not.toHaveBeenCalled()
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    expect(commands.submitReviewDraft).not.toHaveBeenCalled()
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
      draftGeneration: 0,
      sessionDraft: null,
    } satisfies ReviewDraftTabState
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/single.ts')}"]`)
    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('nice catch')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()

    expect(useReviewDraftsStore().records['tab-1']?.draft?.comments ?? []).toHaveLength(0)
    expect(wrapper.text()).not.toContain(REVIEW_DRAFT_COPY.anchorUnavailable)
    const published = useMessagesStore().items.filter(item => item.text === REVIEW_DRAFT_COPY.anchorUnavailable)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    await useReviewDraftsStore().close('tab-1')
    wrapper.unmount()
  })

  it('reports a distinct reason when the anchor check itself fails, instead of the structural "cannot anchor" copy (NGG-232 round3)', async () => {
    useReviewDraftsStore().records['tab-1'] = {
      context: { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 1 },
      localRepositoryId: 'ngg-341-pending-local-repo-id',
      repoPath: '/path',
      pullRequestId: 'pr-1',
      draft: null,
      syncState: 'unsynced',
      error: null,
      submitting: false,
      submitError: null,
      receipt: null,
      persistedCommentIds: {},
      saveGeneration: 0,
      draftGeneration: 0,
      sessionDraft: null,
    } satisfies ReviewDraftTabState
    const failure = 'backend unreachable'
    commands.computeAnchorContextHash.mockRejectedValue(new Error(failure))
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: singleLineFile, selectedPath: 'src/single.ts', reviewTabId: 'tab-1', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
    })
    const trigger = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/single.ts')}"]`)
    await trigger.trigger('click')
    await wrapper.get('textarea').setValue('nice catch')
    const save = wrapper.findAll('button').filter(button => button.text() === REVIEW_DRAFT_COPY.addComment).at(-1)!
    await save.trigger('click')
    await flushPromises()

    expect(useReviewDraftsStore().records['tab-1']?.draft?.comments ?? []).toHaveLength(0)
    expect(wrapper.text()).not.toContain(failure)
    expect(wrapper.text()).not.toContain(REVIEW_DRAFT_COPY.anchorCheckFailed)
    const published = useMessagesStore().items.filter(item => item.text === failure)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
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
    const trigger = wrapper.get(`[aria-label="${REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/single.ts')}"]`)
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
  it('renders the changed files as collapsible directory nodes carrying their change counts', async () => {
    const topLevelDirectories = new Set(nestedPaths.map(path => path.slice(0, path.indexOf('/'))))
    expect(topLevelDirectories.size).toBeGreaterThan(0)
    expect(nestedFiles.length).toBeGreaterThan(topLevelDirectories.size)

    const wrapper = mount(GcPrDiffViewer, { props: { files: nestedFiles, selectedPath: nestedPaths[0] } })
    expect(directoryNames(wrapper)).toEqual(['docs', 'src', 'src/components', 'src/stores'])
    expect(directoryNames(wrapper).filter(name => !name.includes('/'))).toHaveLength(topLevelDirectories.size)
    expect(listedTitles(wrapper)).toHaveLength(nestedFiles.length)
    const root = wrapper.get('[data-directory-node="src"]')
    expect(root.text()).toContain(REVIEW_FILE_TREE_COPY.directoryCount(
      nestedPaths.filter(path => path.startsWith('src/')).length,
    ))

    await root.trigger('click')
    expect(root.attributes('aria-expanded')).toBe('false')
    expect(directoryNames(wrapper)).toEqual(['docs', 'src'])
    expect(listedTitles(wrapper)).toEqual(['docs/guide.md'])

    await root.trigger('click')
    expect(root.attributes('aria-expanded')).toBe('true')
    expect(listedTitles(wrapper)).toHaveLength(nestedFiles.length)
    wrapper.unmount()
  })

  it('scopes the file tree to a review stack and steps only through its files', async () => {
    const scopedPaths = ['docs/guide.md', 'src/stores/one.ts']
    const included = nestedFiles.filter(file => scopedPaths.includes(file.path))
    const excluded = nestedFiles.filter(file => !scopedPaths.includes(file.path))
    expect(included.length).toBeGreaterThan(0)
    expect(excluded.length).toBeGreaterThan(0)
    expect(included.length + excluded.length).toBe(nestedFiles.length)

    const stackScope = { title: 'Storage route', paths: scopedPaths }
    const wrapper = mount(GcPrDiffViewer, { props: { files: nestedFiles, selectedPath: 'docs/guide.md', stackScope } })
    expect([...listedTitles(wrapper)].sort()).toEqual(included.map(file => file.path).sort())
    for (const file of excluded) expect(listedTitles(wrapper)).not.toContain(file.path)
    expect(wrapper.get('.diff-file-scope').text())
      .toContain(REVIEW_FILE_TREE_COPY.scopeSummary(stackScope.title, included.length))

    const next = wrapper.get(`[aria-label="${REVIEW_DIFF_COPY.nextFile}"]`)
    await next.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/stores/one.ts'])
    await wrapper.setProps({ selectedPath: 'src/stores/one.ts' })
    await next.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['docs/guide.md'])
    const emitted = wrapper.emitted('selectedPath') ?? []
    for (const file of excluded) expect(emitted).not.toContainEqual([file.path])

    await wrapper.setProps({ stackScope: null })
    expect(listedTitles(wrapper)).toHaveLength(nestedFiles.length)
    wrapper.unmount()
  })

  it('clears the stack scope from the file list banner', async () => {
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: nestedFiles, selectedPath: 'docs/guide.md', stackScope: { title: 'Storage route', paths: ['docs/guide.md'] } },
    })
    const clear = wrapper.findAll('button').find(button => button.text() === REVIEW_FILE_TREE_COPY.clearScope)!
    await clear.trigger('click')
    expect(wrapper.emitted('clearStackScope')).toHaveLength(1)
    wrapper.unmount()
  })

  it('separates a directory row from a file row sharing its path', async () => {
    const collisionPath = 'docs/api'
    const collidingFiles: ProviderChangedFile[] = [
      { path: collisionPath, previousPath: null, kind: 'deleted', additions: 0, deletions: 4, binary: false, patch: null },
      { path: `${collisionPath}/index.md`, previousPath: null, kind: 'added', additions: 4, deletions: 0, binary: false, patch: null },
    ]
    const wrapper = mount(GcPrDiffViewer, { props: { files: collidingFiles, selectedPath: collisionPath } })

    const rows = wrapper.findAll('[role="treeitem"]')
    const rowIds = rows.map(row => row.attributes('data-row-id') ?? '')
    expect(rows.length).toBeGreaterThan(collidingFiles.length)
    expect(rowIds.every(id => id.length > 0)).toBe(true)
    expect(new Set(rowIds).size).toBe(rowIds.length)

    const directoryRow = wrapper.get(`[data-directory-node="${collisionPath}"]`)
    const fileRow = rows.find(row => row.attributes('data-file-index') === '0')!
    expect(fileRow.attributes('title')).toBe(collisionPath)
    expect(fileRow.attributes('data-row-id')).not.toBe(directoryRow.attributes('data-row-id'))
    expect(rows.filter(row => row.attributes('tabindex') === '0')).toHaveLength(1)

    await fileRow.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual([collisionPath])
    expect(directoryRow.attributes('aria-expanded')).toBe('true')
    wrapper.unmount()
  })

  it('keeps exactly one tabbable row when a stack scope replaces the visible files', async () => {
    const scopedPath = 'src/stores/one.ts'
    const wrapper = mount(GcPrDiffViewer, { props: { files: nestedFiles, selectedPath: nestedPaths[0] } })
    const tabbable = () => wrapper.findAll('[role="treeitem"]').filter(row => row.attributes('tabindex') === '0')
    expect(wrapper.findAll('[role="treeitem"]').length).toBeGreaterThan(1)
    expect(tabbable()).toHaveLength(1)

    await wrapper.setProps({ stackScope: { title: 'Storage route', paths: [scopedPath] }, selectedPath: scopedPath })

    expect(listedTitles(wrapper)).toEqual([scopedPath])
    expect(wrapper.findAll('[role="treeitem"]').length).toBeGreaterThan(0)
    expect(tabbable()).toHaveLength(1)
    expect(tabbable()[0]!.attributes('data-file-index')).toBe('0')
    wrapper.unmount()
  })

  it('NGG-1667 gives gutter comment buttons file-qualified labels and explains a blocked state', async () => {
    seedDraftRecord('tab-1')
    const labelsFor = async (selectedPath: string, localAnalysisMode: boolean) => {
      const wrapper = mount(GcPrDiffViewer, {
        props: { files, selectedPath, reviewTabId: 'tab-1', baseOid: anchorBaseOid, headOid: anchorHeadOid, localAnalysisMode },
      })
      await flushPromises()
      const buttons = wrapper.findAll('.line-comment-affordance')
      expect(buttons.length).toBeGreaterThan(0)
      const result = {
        labels: buttons.map(button => button.attributes('aria-label')),
        blocked: buttons.map(button => button.attributes('aria-disabled')),
        titles: buttons.map(button => button.attributes('title')),
        descriptions: buttons.map(button => button.attributes('aria-description')),
        disabledAttributes: buttons.map(button => button.attributes('disabled')),
      }
      wrapper.unmount()
      return result
    }
    const first = await labelsFor('src/a.ts', false)
    const second = await labelsFor('src/b.ts', false)
    const everyLabel = [...first.labels, ...second.labels]
    expect(new Set(everyLabel).size).toBe(everyLabel.length)
    first.labels.forEach(label => expect(label).toContain('src/a.ts'))
    second.labels.forEach(label => expect(label).toContain('src/b.ts'))
    expect(first.blocked.every(value => value === undefined)).toBe(true)

    const blocked = await labelsFor('src/a.ts', true)
    expect(blocked.blocked.every(value => value === 'true')).toBe(true)
    expect(blocked.titles.every(title => title === REVIEW_DRAFT_COPY.localAnalysisTitle)).toBe(true)
    expect(blocked.descriptions.every(description => description === REVIEW_DRAFT_COPY.localAnalysisTitle)).toBe(true)
    expect(blocked.disabledAttributes.every(value => value === undefined)).toBe(true)
  })

  it('NGG-1667 gives split context lines one uniquely named comment button', async () => {
    seedDraftRecord('tab-1')
    await useSettingsStore().setDiffLayout('split')
    const wrapper = mount(GcPrDiffViewer, {
      props: { files: contextFile, selectedPath: 'src/context.ts', reviewTabId: 'tab-1', baseOid: anchorBaseOid, headOid: anchorHeadOid },
    })
    await flushPromises()
    const buttons = wrapper.findAll('.line-comment-affordance')
    expect(buttons).toHaveLength(3)
    const labels = buttons.map(button => button.attributes('aria-label'))
    expect(new Set(labels).size).toBe(buttons.length)
    expect(labels).toContain(REVIEW_DRAFT_COPY.addCommentInFile('new', 1, 'src/context.ts'))
    expect(labels).toContain(REVIEW_DRAFT_COPY.addCommentInFile('old', 2, 'src/context.ts'))
    expect(labels).toContain(REVIEW_DRAFT_COPY.addCommentInFile('new', 2, 'src/context.ts'))
    wrapper.unmount()
  })
})
