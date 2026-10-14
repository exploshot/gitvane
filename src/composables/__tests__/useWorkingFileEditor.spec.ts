import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, shallowRef } from 'vue'

import { useWorkingFileEditor } from '@/composables/useWorkingFileEditor'
import { SOURCE_EDIT, SOURCE_EDIT_COPY, SOURCE_UNAVAILABLE_COPY } from '@/constants/sourceEdit'
import { discardDraft, draftKey, readDraft, resetWorkingFileDrafts, useWorkingFileDraftsStore, writeDraft } from '@/stores/workingFileDrafts'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError, WorkingFileVersion } from '@/types/generated/bindings'

const { readWorkingFile } = vi.hoisted(() => ({ readWorkingFile: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { readWorkingFile } }))
enableAutoUnmount(afterEach)

const REPO = '/repo'
const PATH = 'a.txt'
const ORIGINAL = 'line1\nline2\n'
const EDITED = 'line1\nline2 changed\n'
const NEWER = 'line1\nline2 changed again\n'
const DISK = 'rewritten by another process\n'
const SCOPE = 'c'.repeat(40)
const VERSION: WorkingFileVersion = {
  scope: SCOPE, identity: '1'.repeat(40), blobOid: 'a'.repeat(40), mode: 0o644,
}
const NEXT_VERSION: WorkingFileVersion = {
  scope: SCOPE, identity: '2'.repeat(40), blobOid: 'b'.repeat(40), mode: 0o644,
}
const SAME_BYTES_VERSION: WorkingFileVersion = { ...VERSION, identity: '3'.repeat(40) }
const STALE: IpcError = { code: 'working_file_stale', message: 'changed on disk' }
const PUBLISHED: IpcError = { code: 'working_file_published', message: 'written, then changed' }

function editable(content = ORIGINAL, version = VERSION, path = PATH) {
  return { status: 'ok', data: { kind: 'editable', path, content, version } }
}

beforeEach(() => {
  setActivePinia(createPinia())
  resetWorkingFileDrafts()
  readWorkingFile.mockReset()
  readWorkingFile.mockResolvedValue(editable())
})

type Save = (path: string, content: string, version: WorkingFileVersion) => Promise<IpcError | null>

function setup(save = vi.fn<Save>()) {
  const repoPath = shallowRef<string | null>(REPO)
  const path = shallowRef<string | null>(PATH)
  const allowed = shallowRef(true)
  let state!: ReturnType<typeof useWorkingFileEditor>
  const wrapper = mount(defineComponent({
    setup() {
      state = useWorkingFileEditor(repoPath, path, allowed, save)
      return () => null
    },
  }))
  return { repoPath, path, allowed, save, state, wrapper }
}

function exhaustDraftCapacity(): void {
  discardDraft(draftKey(REPO, PATH))
  for (let index = 0; index < SOURCE_EDIT.maximumDrafts; index += 1) {
    expect(writeDraft(draftKey(REPO, `occupied-${index}.txt`), {
      content: EDITED, original: ORIGINAL, version: VERSION,
    })).toBe(true)
  }
}

describe('working file editor', () => {
  it('publishes a failed read from the store action exactly once', async () => {
    readWorkingFile.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'read failed' } })
    const result = await useWorkingFileDraftsStore().read(REPO, PATH, () => true)
    expect(result).toEqual({ kind: 'unavailable', message: 'read failed', draft: null })
    expect(readWorkingFile).toHaveBeenCalledWith(REPO, PATH)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe('read failed')
    expect(useMessagesStore().items[0]?.count).toBe(1)
  })

  it('reads the selected file through IPC instead of reconstructing the displayed hunks', async () => {
    const { state } = setup()
    await state.openEditor()
    expect(readWorkingFile.mock.calls).toEqual([[REPO, PATH]])
    expect(state.phase.value).toBe('editing')
    expect(state.content.value).toBe(ORIGINAL)
    expect(state.dirty.value).toBe(false)
    expect(state.stale.value).toBe(false)
  })

  it('reports each unavailable reason and never enters the editing phase', async () => {
    const reasons = Object.keys(SOURCE_UNAVAILABLE_COPY) as (keyof typeof SOURCE_UNAVAILABLE_COPY)[]
    expect(reasons.length).toBeGreaterThanOrEqual(6)
    let checked = 0
    for (const reason of reasons) {
      checked += 1
      readWorkingFile.mockResolvedValue({ status: 'ok', data: { kind: 'unavailable', path: PATH, reason } })
      const { state } = setup()
      await state.openEditor()
      expect(state.phase.value, reason).toBe('unavailable')
      expect(state.error.value, reason).toBe(SOURCE_UNAVAILABLE_COPY[reason])
    }
    expect(checked).toBe(reasons.length)
  })

  it('rejects a malformed or foreign-path read payload rather than editing an unvalidated response', async () => {
    const payloads = [
      { kind: 'editable', path: PATH, content: ORIGINAL, version: { ...VERSION, blobOid: 'nothex' } },
      { kind: 'editable', path: PATH, content: ORIGINAL, version: { blobOid: VERSION.blobOid, mode: 0o644 } },
      { kind: 'editable', path: PATH, content: ORIGINAL, version: { ...VERSION, scope: 'nothex' } },
      { kind: 'editable', path: PATH, content: ORIGINAL, version: { ...VERSION, identity: '' } },
      { kind: 'editable', path: 'other.txt', content: ORIGINAL, version: VERSION },
      { kind: 'unavailable', path: 'other.txt', reason: 'missing' },
    ]
    let checked = 0
    for (const data of payloads) {
      checked += 1
      readWorkingFile.mockResolvedValue({ status: 'ok', data })
      const { state } = setup()
      await state.openEditor()
      expect(state.phase.value, JSON.stringify(data)).toBe('unavailable')
      expect(state.error.value, JSON.stringify(data)).toBe(SOURCE_EDIT_COPY.invalid)
    }
    expect(checked).toBe(payloads.length)
  })

  it('keeps the draft after a failed save and reports the retained reason specifically', async () => {
    const failures: [IpcError, string][] = [
      [STALE, SOURCE_EDIT_COPY.stale],
      [PUBLISHED, SOURCE_EDIT_COPY.published],
    ]
    let checked = 0
    for (const [failure, message] of failures) {
      checked += 1
      resetWorkingFileDrafts()
      const save = vi.fn<Save>().mockResolvedValue(failure)
      const { state } = setup(save)
      await state.openEditor()
      state.update(EDITED)
      await state.submit()
      expect(save.mock.calls, failure.code).toEqual([[PATH, EDITED, VERSION]])
      expect(state.phase.value, failure.code).toBe('editing')
      expect(state.content.value, failure.code).toBe(EDITED)
      expect(state.dirty.value, failure.code).toBe(true)
      expect(state.stale.value, failure.code).toBe(true)
      expect(state.error.value, failure.code).toBe(message)
      expect(state.draftCount.value, failure.code).toBe(1)
    }
    expect(checked).toBe(failures.length)
  })

  it('closes and forgets the draft only after a confirmed save', async () => {
    const save = vi.fn<Save>().mockResolvedValue(null)
    const { state } = setup(save)
    await state.openEditor()
    state.update(EDITED)
    expect(state.draftCount.value).toBe(1)
    await state.submit()
    expect(state.phase.value).toBe('closed')
    expect(state.content.value).toBe('')
    expect(state.draftCount.value).toBe(0)
  })

  it('releases only the exact submitted draft so a late save cannot wipe newer edits', async () => {
    let release!: (value: IpcError | null) => void
    const slow = vi.fn<Save>(() => new Promise<IpcError | null>(done => { release = done }))
    const first = setup(slow)
    await first.state.openEditor()
    first.state.update(EDITED)
    const pending = first.state.submit()

    const second = setup(vi.fn<Save>())
    await second.state.openEditor()
    expect(second.state.content.value).toBe(EDITED)
    second.state.update(NEWER)

    release(null)
    await pending

    expect(first.state.phase.value).toBe('closed')
    expect(second.state.draftCount.value).toBe(1)
    expect(readDraft(draftKey(REPO, PATH))?.content).toBe(NEWER)
  })

  it('restores an unsaved draft after navigating away and back while the file is unchanged', async () => {
    const { state, path } = setup()
    await state.openEditor()
    state.update(EDITED)
    path.value = 'b.txt'
    expect(state.phase.value).toBe('closed')
    expect(state.draftCount.value).toBe(1)
    path.value = PATH
    await state.openEditor()
    expect(state.content.value).toBe(EDITED)
    expect(state.dirty.value).toBe(true)
    expect(state.stale.value).toBe(false)
  })

  it('survives an unmounted panel and restores the draft into a freshly mounted editor', async () => {
    const first = setup()
    await first.state.openEditor()
    first.state.update(EDITED)
    first.wrapper.unmount()
    expect(readDraft(draftKey(REPO, PATH))?.content).toBe(EDITED)

    const second = setup()
    await second.state.openEditor()
    expect(second.state.content.value).toBe(EDITED)
    expect(second.state.dirty.value).toBe(true)
  })

  it('publishes a navigation retention failure once', async () => {
    const { state, path, wrapper } = setup()
    await state.openEditor()
    state.update(EDITED)
    exhaustDraftCapacity()
    path.value = 'next.txt'
    wrapper.unmount()
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    expect(messages.items.filter(item => item.text === SOURCE_EDIT_COPY.draftLimit)).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(SOURCE_EDIT_COPY.draftLimit)
    expect(messages.items[0]?.count).toBe(1)
  })

  it('publishes an edit retention failure once at the edit attempt', async () => {
    const { state } = setup()
    await state.openEditor()
    state.update(EDITED)
    exhaustDraftCapacity()
    state.update(NEWER)
    const messages = useMessagesStore()
    expect(state.error.value).toBe(SOURCE_EDIT_COPY.draftLimit)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
  })

  it('records a failed save without publishing its retention failure', async () => {
    const save = vi.fn<Save>().mockResolvedValue(STALE)
    const { state } = setup(save)
    await state.openEditor()
    state.update(EDITED)
    exhaustDraftCapacity()
    await state.submit()
    expect(state.error.value).toBe(SOURCE_EDIT_COPY.stale)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('publishes a disposal retention failure once', async () => {
    const { state, wrapper } = setup()
    await state.openEditor()
    state.update(EDITED)
    exhaustDraftCapacity()
    wrapper.unmount()
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(SOURCE_EDIT_COPY.draftLimit)
    expect(messages.items[0]?.count).toBe(1)
  })

  it('retains the draft when the file changed on disk and refuses to adopt the new content', async () => {
    const save = vi.fn<Save>().mockResolvedValue(STALE)
    const { state, path } = setup(save)
    await state.openEditor()
    state.update(EDITED)
    await state.submit()
    expect(state.stale.value).toBe(true)

    path.value = 'b.txt'
    path.value = PATH
    readWorkingFile.mockResolvedValue(editable(DISK, NEXT_VERSION))
    await state.openEditor()

    expect(state.content.value).toBe(EDITED)
    expect(state.version.value).toEqual(VERSION)
    expect(state.dirty.value).toBe(true)
    expect(state.stale.value).toBe(true)
    expect(state.error.value).toBe(SOURCE_EDIT_COPY.stale)
    expect(state.draftCount.value).toBe(1)
  })

  it('treats an identical-bytes replacement on disk as a stale reopen rather than a clean read', async () => {
    const { state, path } = setup()
    await state.openEditor()
    state.update(EDITED)
    path.value = 'b.txt'
    path.value = PATH
    readWorkingFile.mockResolvedValue(editable(ORIGINAL, SAME_BYTES_VERSION))
    await state.openEditor()

    expect(state.content.value).toBe(EDITED)
    expect(state.version.value).toEqual(VERSION)
    expect(state.stale.value).toBe(true)
  })

  it('keeps the draft when the file became unavailable and never blanks the authored text', async () => {
    const { state, path } = setup()
    await state.openEditor()
    state.update(EDITED)
    path.value = 'b.txt'
    path.value = PATH
    readWorkingFile.mockResolvedValue({ status: 'ok', data: { kind: 'unavailable', path: PATH, reason: 'missing' } })
    await state.openEditor()

    expect(state.phase.value).toBe('editing')
    expect(state.content.value).toBe(EDITED)
    expect(state.stale.value).toBe(true)
    expect(state.error.value).toBe(SOURCE_UNAVAILABLE_COPY.missing)
  })

  it('discards the draft only through the explicit reload control', async () => {
    const save = vi.fn<Save>().mockResolvedValue(STALE)
    const { state } = setup(save)
    await state.openEditor()
    state.update(EDITED)
    await state.submit()
    readWorkingFile.mockResolvedValue(editable(DISK, NEXT_VERSION))

    await state.reload()

    expect(state.content.value).toBe(DISK)
    expect(state.version.value).toEqual(NEXT_VERSION)
    expect(state.dirty.value).toBe(false)
    expect(state.stale.value).toBe(false)
    expect(state.error.value).toBeNull()
    expect(state.draftCount.value).toBe(0)
  })

  it('discards the draft on cancel and leaves the file untouched', async () => {
    const save = vi.fn<Save>().mockResolvedValue(null)
    const { state } = setup(save)
    await state.openEditor()
    state.update(EDITED)
    state.cancelEditor()
    expect(state.phase.value).toBe('closed')
    expect(state.draftCount.value).toBe(0)
    expect(save).not.toHaveBeenCalled()
    await state.openEditor()
    expect(state.content.value).toBe(ORIGINAL)
  })

  it('marks the editor busy while a save is in flight and ignores further edits', async () => {
    let release!: (value: IpcError | null) => void
    const save = vi.fn<Save>(() => new Promise<IpcError | null>(done => { release = done }))
    const { state } = setup(save)
    await state.openEditor()
    state.update(EDITED)
    const pending = state.submit()
    expect(state.phase.value).toBe('saving')
    expect(state.busy.value).toBe(true)
    state.update('ignored while saving')
    expect(state.content.value).toBe(EDITED)
    release(null)
    await pending
    expect(state.phase.value).toBe('closed')
  })

  it('refuses to open or save when the surface is not editable', async () => {
    const save = vi.fn<Save>().mockResolvedValue(null)
    const { state, allowed } = setup(save)
    allowed.value = false
    await state.openEditor()
    expect(readWorkingFile).not.toHaveBeenCalled()
    expect(state.phase.value).toBe('closed')
    allowed.value = true
    await state.openEditor()
    state.update(EDITED)
    allowed.value = false
    await state.submit()
    expect(save).not.toHaveBeenCalled()
  })

  it('refuses a draft larger than the editing limit before calling the backend', async () => {
    const save = vi.fn<Save>().mockResolvedValue(null)
    const { state } = setup(save)
    await state.openEditor()
    state.update('é'.repeat(SOURCE_EDIT.maximumBytes / 2 + 1))
    expect(state.error.value).toBe(SOURCE_EDIT_COPY.tooLarge)
    expect(state.draftCount.value).toBe(0)
    expect(readDraft(draftKey(REPO, PATH))).toBeUndefined()
    await state.submit()
    expect(save).not.toHaveBeenCalled()
    expect(state.error.value).toBe(SOURCE_EDIT_COPY.tooLarge)
    expect(state.phase.value).toBe('editing')
  })

  it('preserves the last valid draft when rejecting an oversized update before navigation', async () => {
    const { state, path } = setup()
    await state.openEditor()
    state.update(EDITED)
    state.update('é'.repeat(SOURCE_EDIT.maximumBytes / 2 + 1))

    expect(state.content.value).toBe(EDITED)
    expect(state.error.value).toBe(SOURCE_EDIT_COPY.tooLarge)
    expect(readDraft(draftKey(REPO, PATH))?.content).toBe(EDITED)

    path.value = 'b.txt'
    path.value = PATH
    await state.openEditor()

    expect(state.content.value).toBe(EDITED)
    expect(state.dirty.value).toBe(true)
    expect(state.draftCount.value).toBe(1)
  })

  it('refuses to open another editor at the retention bound instead of evicting unsaved work', async () => {
    readWorkingFile.mockImplementation((_repo: string, selected: string) => Promise.resolve(editable(ORIGINAL, VERSION, selected)))
    const { state, path } = setup()
    let retained = 0
    for (let index = 0; index < SOURCE_EDIT.maximumDrafts; index += 1) {
      path.value = `file-${index}.txt`
      await state.openEditor()
      expect(state.phase.value).toBe('editing')
      state.update(`${EDITED}${index}`)
      retained += 1
    }
    expect(retained).toBe(SOURCE_EDIT.maximumDrafts)
    expect(state.draftCount.value).toBe(SOURCE_EDIT.maximumDrafts)

    path.value = 'one-too-many.txt'
    await state.openEditor()

    expect(state.phase.value).toBe('unavailable')
    expect(state.error.value).toBe(SOURCE_EDIT_COPY.draftLimit)
    expect(state.draftCount.value).toBe(SOURCE_EDIT.maximumDrafts)
    expect(readDraft(draftKey(REPO, 'file-0.txt'))?.content).toBe(`${EDITED}0`)
    expect(readDraft(draftKey(REPO, 'one-too-many.txt'))).toBeUndefined()

    path.value = 'file-0.txt'
    await state.openEditor()
    expect(state.content.value).toBe(`${EDITED}0`)
  })
})
