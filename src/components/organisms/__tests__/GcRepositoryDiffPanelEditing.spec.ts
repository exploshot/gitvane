import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import { SOURCE_EDIT, SOURCE_EDIT_COPY, SOURCE_UNAVAILABLE_COPY } from '@/constants/sourceEdit'
import { DIFF_CONTEXT_COPY } from '@/constants/diffContext'
import { discardDraft, draftKey, readDraft, resetWorkingFileDrafts, useWorkingFileDraftsStore, writeDraft } from '@/stores/workingFileDrafts'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import type { IpcError, WorkingFileVersion } from '@/types/generated/bindings'

const { getDiffContext, readWorkingFile, saveWorkingFile } = vi.hoisted(() => ({
  getDiffContext: vi.fn(), readWorkingFile: vi.fn(), saveWorkingFile: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { getDiffContext, readWorkingFile, saveWorkingFile } }))
enableAutoUnmount(afterEach)

const ORIGINAL = 'line1\nline2\n'
const EDITED = 'line1\nline2 changed\n'
const DISK = 'rewritten by another process\n'
const SCOPE = 'c'.repeat(40)
const VERSION: WorkingFileVersion = {
  scope: SCOPE, identity: '1'.repeat(40), blobOid: 'c'.repeat(40), mode: 0o644,
}
const NEXT_VERSION: WorkingFileVersion = {
  scope: SCOPE, identity: '2'.repeat(40), blobOid: 'd'.repeat(40), mode: 0o644,
}
const STALE: IpcError = { code: 'working_file_stale', message: 'changed on disk' }
const EDIT = '[data-ui="repo.diff.edit"]'
const INPUT = '[data-ui="repo.diff.editor-input"]'
const SAVE = '[data-ui="repo.diff.editor-save"]'
const CANCEL = '[data-ui="repo.diff.editor-cancel"]'
const RELOAD = '[data-ui="repo.diff.editor-reload"]'
const ERROR = '[data-ui="repo.diff.editor-error"]'
const READ_ONLY = '[data-ui="repo.diff.read-only"]'
const EXPECTED_CONTEXT_WARNING_COUNT = 1

const base = {
  file: diffFile, path: 'after.ts', repoPath: '/repo',
  comparison: 'Working tree to index', contextKey: 'repo-a', focused: false,
}

function reply(content = ORIGINAL, version = VERSION, path = 'after.ts') {
  return { status: 'ok', data: { kind: 'editable', path, content, version } }
}

beforeEach(() => {
  setActivePinia(createPinia())
  resetWorkingFileDrafts()
  getDiffContext.mockReset()
  readWorkingFile.mockReset()
  saveWorkingFile.mockReset()
  readWorkingFile.mockResolvedValue(reply())
})

function panel(overrides: Record<string, unknown> = {}) {
  const save = vi.fn<(path: string, content: string, version: WorkingFileVersion) => Promise<IpcError | null>>()
  save.mockResolvedValue(null)
  const wrapper = mount(GcRepositoryDiffPanel, { props: { ...base, editable: true, save, ...overrides } })
  return { wrapper, save }
}

function panelWithStoreSave() {
  const store = useRepositoryStore()
  store.repoPath = base.repoPath
  store.loadState = 'ready'
  store.diffLoadState = 'ready'
  store.diffFiles = structuredClone([diffFile])
  return { wrapper: mount(GcRepositoryDiffPanel, { props: {
    ...base, editable: true,
    save: (path: string, content: string, version: WorkingFileVersion) => store.saveWorkingFile(path, content, version),
  } }), store }
}

async function openEditor(wrapper: ReturnType<typeof panel>['wrapper']) {
  await wrapper.get(EDIT).trigger('click')
  await flushPromises()
}

function expectEditorMessages(errorCount: number): void {
  const items = useMessagesStore().items
  expect(items).toHaveLength(errorCount + EXPECTED_CONTEXT_WARNING_COUNT)
  expect(items.filter(item => item.severity === 'warning')).toMatchObject([{
    text: DIFF_CONTEXT_COPY.unavailable,
    source: DIFF_CONTEXT_COPY.unavailable,
  }])
  expect(items.filter(item => item.severity === 'error')).toHaveLength(errorCount)
}

describe('working file editing in the diff panel', () => {
  it('registers and settles one editor opening task without inline loading text', async () => {
    let finish!: (value: ReturnType<typeof reply>) => void
    readWorkingFile.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    const { wrapper } = panel()
    await wrapper.get(EDIT).trigger('click')
    const task = tasks.tasks.find(item => item.subject === SOURCE_EDIT_COPY.loading)
    expect(begin.mock.calls.filter(([start]) => start.subject === SOURCE_EDIT_COPY.loading)).toHaveLength(1)
    expect(task).toBeDefined()
    expect(wrapper.find('[data-ui="repo.diff.loading"]').exists()).toBe(false)
    finish(reply())
    await flushPromises()
    expect(settle).toHaveBeenCalledTimes(1)
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks).toHaveLength(0)
  })

  it('fails the editor opening task when the file read fails', async () => {
    let finish!: (value: { status: 'error'; error: IpcError }) => void
    readWorkingFile.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const tasks = useBackgroundTasksStore()
    const fail = vi.spyOn(tasks, 'fail')
    const settle = vi.spyOn(tasks, 'settle')
    const read = vi.spyOn(useWorkingFileDraftsStore(), 'read')
    const { wrapper } = panel()
    await wrapper.get(EDIT).trigger('click')
    const taskId = tasks.tasks.find(task => task.subject === SOURCE_EDIT_COPY.loading)?.id
    expect(taskId).toBeDefined()
    finish({ status: 'error', error: { code: 'git', message: 'File unavailable' } })
    await flushPromises()
    expect(read).toHaveBeenCalledTimes(1)
    expect(readWorkingFile).toHaveBeenCalledWith(base.repoPath, base.path)
    expect(fail).toHaveBeenCalledWith(taskId, 'File unavailable', null, false, undefined, false, undefined)
    expect(settle).not.toHaveBeenCalledWith(taskId)
    expect(tasks.failures.some(failure => failure.message === 'File unavailable')).toBe(true)
    expect(wrapper.find(ERROR).exists()).toBe(false)
    expectEditorMessages(1)
    expect(useMessagesStore().items.find(item => item.severity === 'error')?.text).toBe('File unavailable')
    expect(useMessagesStore().items.find(item => item.severity === 'error')?.count).toBe(1)
    expect(useMessagesStore().items.find(item => item.severity === 'error')?.action).toBeDefined()
  })

  it('publishes one message for each repeated editor read failure', async () => {
    readWorkingFile.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'File unavailable' } })
    const { wrapper } = panel()
    await openEditor(wrapper)
    await wrapper.get(CANCEL).trigger('click')
    expect(useMessagesStore().items.find(item => item.text === 'File unavailable')?.action?.disabled?.()).toBe(false)
    await openEditor(wrapper)

    expect(readWorkingFile).toHaveBeenCalledTimes(2)
    expectEditorMessages(1)
    expect(useMessagesStore().items.find(item => item.text === 'File unavailable')?.count).toBe(2)
  })

  it('marks a non-editable comparison read-only and offers no edit action', () => {
    const wrapper = mount(GcRepositoryDiffPanel, { props: base })
    expect(wrapper.find(EDIT).exists()).toBe(false)
    expect(wrapper.get(READ_ONLY).attributes('title')).toBe(SOURCE_EDIT_COPY.readOnlyReason)
    expect(readWorkingFile).not.toHaveBeenCalled()
  })

  it('disables the edit action for a binary file and names the reason', () => {
    const { wrapper } = panel({ file: { ...diffFile, binary: true } })
    expect(wrapper.get(EDIT).attributes('disabled')).toBeDefined()
    expect(wrapper.get(EDIT).attributes('title')).toBe(SOURCE_UNAVAILABLE_COPY.binary)
  })

  it('reads the file on demand, saves the edited text and returns to the diff', async () => {
    const { wrapper, save } = panel()
    await openEditor(wrapper)
    expect(readWorkingFile.mock.calls).toEqual([['/repo', 'after.ts']])
    const input = wrapper.get(INPUT)
    expect((input.element as HTMLTextAreaElement).value).toBe(ORIGINAL)
    expect(wrapper.get(SAVE).attributes('disabled')).toBeDefined()

    await input.setValue(EDITED)
    expect(wrapper.get(SAVE).attributes('disabled')).toBeUndefined()
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()

    expect(save.mock.calls).toEqual([['after.ts', EDITED, VERSION]])
    expect(wrapper.find(INPUT).exists()).toBe(false)
    expect(wrapper.find(EDIT).exists()).toBe(true)
  })

  it('restores the visible draft when an oversized paste is rejected', async () => {
    const { wrapper } = panel()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(INPUT).setValue('é'.repeat(SOURCE_EDIT.maximumBytes / 2 + 1))
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(INPUT).setValue('é'.repeat(SOURCE_EDIT.maximumBytes / 2 + 1))

    expect((wrapper.get(INPUT).element as HTMLTextAreaElement).value).toBe(EDITED)
    expect(useMessagesStore().items.filter(item => item.text === SOURCE_EDIT_COPY.tooLarge)).toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.text === SOURCE_EDIT_COPY.tooLarge)?.count).toBe(2)
    expectEditorMessages(1)
    expect(readDraft(draftKey('/repo', 'after.ts'))?.content).toBe(EDITED)

    await wrapper.setProps({ path: 'another.ts' })
    expect(readDraft(draftKey('/repo', 'after.ts'))?.content).toBe(EDITED)
  })

  it('keeps the draft visible and names the stale reason when the save is refused', async () => {
    saveWorkingFile.mockResolvedValue({ status: 'error', error: STALE })
    const { wrapper } = panelWithStoreSave()
    expect(wrapper.find(RELOAD).exists()).toBe(false)
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()

    expect((wrapper.get(INPUT).element as HTMLTextAreaElement).value).toBe(EDITED)
    expect(useMessagesStore().items.filter(item => item.text === STALE.message && item.count === 1)).toHaveLength(1)
    expectEditorMessages(1)
    expect(wrapper.get(SAVE).attributes('disabled')).toBeUndefined()
    expect(wrapper.get(RELOAD).text()).toBe(SOURCE_EDIT_COPY.reload)
    expect(wrapper.get(RELOAD).attributes('title')).toBe(SOURCE_EDIT_COPY.reloadReason)
  })

  it('publishes a thrown save failure exactly once from the repository action', async () => {
    saveWorkingFile.mockRejectedValue(new Error('save failed'))
    const { wrapper } = panelWithStoreSave()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()

    expect(useMessagesStore().items.filter(item => item.text === 'save failed' && item.count === 1)).toHaveLength(1)
    expectEditorMessages(1)
  })

  it('publishes each repeated returned save failure once', async () => {
    saveWorkingFile.mockResolvedValue({ status: 'error', error: STALE })
    const { wrapper } = panelWithStoreSave()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()

    expect(saveWorkingFile).toHaveBeenCalledTimes(2)
    expectEditorMessages(1)
    expect(useMessagesStore().items.find(item => item.text === STALE.message)?.count).toBe(2)
  })

  it('publishes only the save failure when retaining its draft also fails', async () => {
    saveWorkingFile.mockResolvedValue({ status: 'error', error: STALE })
    const { wrapper } = panelWithStoreSave()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    discardDraft(draftKey(base.repoPath, base.path))
    for (let index = 0; index < SOURCE_EDIT.maximumDrafts; index += 1) {
      expect(writeDraft(draftKey(base.repoPath, `occupied-${index}.ts`), {
        content: EDITED, original: ORIGINAL, version: VERSION,
      })).toBe(true)
    }
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()

    expectEditorMessages(1)
    expect(useMessagesStore().items.filter(item => item.text === STALE.message)).toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.text === STALE.message)?.count).toBe(1)
  })

  it('publishes an editor error after a failed save when editing resumes', async () => {
    saveWorkingFile.mockRejectedValue(new Error('save failed'))
    const { wrapper } = panelWithStoreSave()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()
    await wrapper.get(INPUT).setValue('é'.repeat(SOURCE_EDIT.maximumBytes / 2 + 1))

    expect(useMessagesStore().items.filter(item => item.text === 'save failed')).toHaveLength(1)
    expect(useMessagesStore().items.filter(item => item.text === SOURCE_EDIT_COPY.tooLarge)).toHaveLength(1)
    expectEditorMessages(2)
  })

  it.each([
    ['CRLF', 'first\r\nsecond\r\n', 'first\nsecond edited\n', 'first\r\nsecond edited\r\n'],
    ['inserted CRLF', 'first\r\nsecond\r\n', 'first\ninserted\nsecond\n', 'first\r\ninserted\r\nsecond\r\n'],
    ['mixed endings', 'first\r\nsecond\nthird\r\nfourth\r', 'first\nsecond edited\nthird\nfourth\n', 'first\r\nsecond edited\nthird\r\nfourth\r'],
    ['no final newline', 'first\r\nsecond', 'first\nsecond edited', 'first\r\nsecond edited'],
    ['CR', 'first\rsecond\r', 'first\nsecond edited\n', 'first\rsecond edited\r'],
  ])('preserves %s bytes through the real textarea input and save', async (_label, original, input, expected) => {
    readWorkingFile.mockResolvedValue(reply(original))
    const { wrapper, save } = panel()
    await openEditor(wrapper)
    expect((wrapper.get(INPUT).element as HTMLTextAreaElement).value).toBe(original.replace(/\r\n?/g, '\n'))
    await wrapper.get(INPUT).setValue(input)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()
    expect(save.mock.calls).toEqual([['after.ts', expected, VERSION]])
  })

  it('retains the editor and stale error while the same working comparison refreshes', async () => {
    saveWorkingFile.mockResolvedValue({ status: 'error', error: STALE })
    const { wrapper } = panelWithStoreSave()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()
    await wrapper.setProps({ editPending: true })
    expect((wrapper.get(INPUT).element as HTMLTextAreaElement).value).toBe(EDITED)
    expect(useMessagesStore().items.some(item => item.text === STALE.message)).toBe(true)
    expect(wrapper.get(SAVE).attributes('disabled')).toBeDefined()
    expect(wrapper.get(RELOAD).attributes('disabled')).toBeDefined()
    await wrapper.setProps({ editPending: false })
    expect(useMessagesStore().items.some(item => item.text === STALE.message)).toBe(true)
    expect(wrapper.get(SAVE).attributes('disabled')).toBeUndefined()
    expect(readWorkingFile).toHaveBeenCalledTimes(1)
    expect(saveWorkingFile).toHaveBeenCalledTimes(1)
  })

  it('keeps the caret at an edit inside a CRLF file', async () => {
    readWorkingFile.mockResolvedValue(reply('first\r\nsecond\r\n'))
    const { wrapper, save } = panel()
    await openEditor(wrapper)
    const input = wrapper.get(INPUT)
    const textarea = input.element as HTMLTextAreaElement
    textarea.setSelectionRange(2, 2)
    textarea.setRangeText('X', 2, 2, 'end')
    await input.trigger('input')
    expect(textarea.value).toBe('fiXrst\nsecond\n')
    expect(textarea.selectionStart).toBe(3)
    expect(textarea.selectionEnd).toBe(3)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()
    expect(save.mock.calls).toEqual([['after.ts', 'fiXrst\r\nsecond\r\n', VERSION]])
  })

  it('keeps the authored text after a stale save, a navigation and a reopen against newer disk content', async () => {
    saveWorkingFile.mockResolvedValue({ status: 'error', error: STALE })
    const { wrapper } = panelWithStoreSave()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()

    await wrapper.setProps({ path: 'other.ts' })
    expect(wrapper.find(INPUT).exists()).toBe(false)
    readWorkingFile.mockResolvedValue(reply(DISK, NEXT_VERSION))
    await wrapper.setProps({ path: 'after.ts' })
    await openEditor(wrapper)

    expect((wrapper.get(INPUT).element as HTMLTextAreaElement).value).toBe(EDITED)
    expect(useMessagesStore().items.some(item => item.text === STALE.message)).toBe(true)
    expect(wrapper.find(RELOAD).exists()).toBe(true)
    expect(readDraft(draftKey('/repo', 'after.ts'))?.content).toBe(EDITED)
  })

  it('replaces the draft with the file on disk only when reload is pressed', async () => {
    saveWorkingFile.mockResolvedValue({ status: 'error', error: STALE })
    const { wrapper } = panelWithStoreSave()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()

    readWorkingFile.mockResolvedValue(reply(DISK, NEXT_VERSION))
    await wrapper.get(RELOAD).trigger('click')
    await flushPromises()

    expect((wrapper.get(INPUT).element as HTMLTextAreaElement).value).toBe(DISK)
    expect(wrapper.find(ERROR).exists()).toBe(false)
    expect(wrapper.find(RELOAD).exists()).toBe(false)
    expect(readDraft(draftKey('/repo', 'after.ts'))).toBeUndefined()
  })

  it('survives a real panel unmount and restores the draft into a freshly mounted panel', async () => {
    const first = panel()
    await openEditor(first.wrapper)
    await first.wrapper.get(INPUT).setValue(EDITED)
    first.wrapper.unmount()
    expect(readDraft(draftKey('/repo', 'after.ts'))?.content).toBe(EDITED)

    const second = panel()
    await openEditor(second.wrapper)
    expect((second.wrapper.get(INPUT).element as HTMLTextAreaElement).value).toBe(EDITED)
    expect(second.wrapper.get(SAVE).attributes('disabled')).toBeUndefined()
  })

  it('refuses to open a further editor at the retention bound instead of evicting a draft', async () => {
    const { wrapper } = panel()
    let opened = 0
    for (let index = 0; index < SOURCE_EDIT.maximumDrafts; index += 1) {
      const path = `file-${index}.ts`
      readWorkingFile.mockResolvedValue(reply(ORIGINAL, VERSION, path))
      await wrapper.setProps({ path })
      await openEditor(wrapper)
      await wrapper.get(INPUT).setValue(`${EDITED}${index}`)
      opened += 1
    }
    expect(opened).toBe(SOURCE_EDIT.maximumDrafts)

    readWorkingFile.mockResolvedValue(reply(ORIGINAL, VERSION, 'one-too-many.ts'))
    await wrapper.setProps({ path: 'one-too-many.ts' })
    await openEditor(wrapper)

    expect(wrapper.find(INPUT).exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === SOURCE_EDIT_COPY.draftLimit)).toBe(true)
    expect(readDraft(draftKey('/repo', 'file-0.ts'))?.content).toBe(`${EDITED}0`)
    expect(readDraft(draftKey('/repo', 'one-too-many.ts'))).toBeUndefined()
  })

  it('cancels without saving and restores the unchanged diff', async () => {
    const { wrapper, save } = panel()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(CANCEL).trigger('click')
    await flushPromises()

    expect(save).not.toHaveBeenCalled()
    expect(wrapper.find(INPUT).exists()).toBe(false)
    expect(wrapper.text()).toContain('removed')
  })

  it('surfaces an unavailable file without offering a text area', async () => {
    const { wrapper, save } = panel()
    readWorkingFile.mockResolvedValue({ status: 'ok', data: { kind: 'unavailable', path: 'after.ts', reason: 'notUtf8' } })
    await openEditor(wrapper)

    expect(wrapper.find(INPUT).exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === SOURCE_UNAVAILABLE_COPY.notUtf8)).toBe(true)
    expect(save).not.toHaveBeenCalled()
    await wrapper.get(CANCEL).trigger('click')
    expect(wrapper.find(EDIT).exists()).toBe(true)
  })

  it('disables both actions while a save is in flight', async () => {
    const { wrapper, save } = panel()
    let release!: (value: IpcError | null) => void
    save.mockImplementation(() => new Promise<IpcError | null>(done => { release = done }))
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.get(SAVE).trigger('click')
    await flushPromises()

    expect(wrapper.get(INPUT).attributes('disabled')).toBeDefined()
    expect(wrapper.get(SAVE).attributes('disabled')).toBeDefined()
    expect(wrapper.get(CANCEL).attributes('disabled')).toBeDefined()
    release(null)
    await flushPromises()
    expect(wrapper.find(INPUT).exists()).toBe(false)
  })

  it('closes the editor and keeps the draft when the selected file changes underneath', async () => {
    const { wrapper } = panel()
    await openEditor(wrapper)
    await wrapper.get(INPUT).setValue(EDITED)
    await wrapper.setProps({ path: 'other.ts' })
    expect(wrapper.find(INPUT).exists()).toBe(false)

    await wrapper.setProps({ path: 'after.ts' })
    await openEditor(wrapper)
    expect((wrapper.get(INPUT).element as HTMLTextAreaElement).value).toBe(EDITED)
  })
})


it('keeps the same focused editor and draft through a same-path diff refresh', async () => {
  const save = vi.fn().mockResolvedValue(null)
  const wrapper = mount(GcRepositoryDiffPanel, { attachTo: document.body,
    props: { ...base, editable: true, save } })
  await openEditor(wrapper)
  const input = wrapper.get<HTMLTextAreaElement>(INPUT)
  await input.setValue(EDITED)
  input.element.focus()
  expect(document.activeElement).toBe(input.element)
  await wrapper.setProps({ file: undefined, loading: true, editPending: true })
  expect(wrapper.get(INPUT).element).toBe(input.element)
  expect(document.activeElement).toBe(input.element)
  expect(input.element.value).toBe(EDITED)
  expect(input.element.disabled).toBe(false)
  expect(input.element.readOnly).toBe(true)
  expect(wrapper.find('[data-ui="repo.diff.loading"]').exists()).toBe(false)
  expect(wrapper.get(SAVE).attributes('disabled')).toBeDefined()
  await wrapper.setProps({ file: { ...diffFile }, loading: false, editPending: false })
  expect(wrapper.get(INPUT).element).toBe(input.element)
  expect(document.activeElement).toBe(input.element)
  expect(input.element.value).toBe(EDITED)
  expect(input.element.readOnly).toBe(false)
  expect(readWorkingFile).toHaveBeenCalledTimes(1)
  expect(save).not.toHaveBeenCalled()
})

it.each(['path', 'binary', 'comparison'] as const)('fences the existing editor when %s changes during refresh', async change => {
  const { wrapper } = panel()
  await openEditor(wrapper)
  await wrapper.get(INPUT).setValue(EDITED)
  await wrapper.setProps({ file: undefined, loading: true })
  expect(wrapper.find(INPUT).exists()).toBe(true)
  if (change === 'path') await wrapper.setProps({ path: 'other.ts' })
  else if (change === 'binary') await wrapper.setProps({ file: { ...diffFile, binary: true }, loading: false })
  else await wrapper.setProps({ contextKey: 'other-comparison' })
  expect(wrapper.find(INPUT).exists()).toBe(false)
  expect(readDraft(draftKey('/repo', 'after.ts'))?.content).toBe(EDITED)
  expect(readWorkingFile).toHaveBeenCalledTimes(1)
})
