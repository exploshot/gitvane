import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

import { toIpcError } from '@/utils/ipcError'
import { isRecord } from '@/composables/validation'
import { SOURCE_EDIT_COPY } from '@/constants/sourceEdit'
import {
  discardDraft, draftKey, isWorkingFileVersion, releaseDraft, useWorkingFileDraftsStore,
  workingFileDraftCount,
} from '@/stores/workingFileDrafts'
import type {
  IpcError, WorkingFileSave, WorkingFileVersion,
} from '@/types/generated/bindings'

const RETAIN_COPY: Record<string, string> = {
  working_file_stale: SOURCE_EDIT_COPY.stale,
  working_file_published: SOURCE_EDIT_COPY.published,
}
type RetainOrigin = 'edit' | 'navigation' | 'disposal' | 'save'
export type SourceEditPhase = 'closed' | 'loading' | 'editing' | 'saving' | 'unavailable'

export type SaveWorkingFile = (
  path: string,
  content: string,
  version: WorkingFileVersion,
) => Promise<IpcError | null>

export function isWorkingFileSave(value: unknown, path: string): value is WorkingFileSave {
  return isRecord(value) && value.path === path && isWorkingFileVersion(value.version)
}

function failureMessage(error: IpcError | null): string {
  if (error === null) return SOURCE_EDIT_COPY.failed
  return RETAIN_COPY[error.code] ?? error.message
}

export function useWorkingFileEditor(
  repoPath: Readonly<Ref<string | null>>,
  path: Readonly<Ref<string | null>>,
  editable: Readonly<Ref<boolean>>,
  save: SaveWorkingFile,
) {
  const phase = ref<SourceEditPhase>('closed')
  const content = ref('')
  const error = ref<string | null>(null)
  const version = shallowRef<WorkingFileVersion | null>(null)
  const original = ref('')
  const stale = ref(false)
  const drafts = useWorkingFileDraftsStore()
  let activeKey: string | null = null
  let generation = 0
  let disposed = false

  const busy = computed(() => phase.value === 'loading' || phase.value === 'saving')
  const dirty = computed(() => version.value !== null && content.value !== original.value)
  const draftCount = computed(() => workingFileDraftCount())

  function setFailure(message: string): void {
    error.value = message
  }

  function retain(origin: RetainOrigin): string | null {
    if (activeKey === null || version.value === null) return null
    const failure = drafts.retain(repoPath.value, path.value, activeKey,
      { content: content.value, original: original.value, version: version.value }, origin !== 'save')
    if (failure !== null) setFailure(failure)
    return failure
  }

  function clear(next: SourceEditPhase): void {
    generation += 1
    activeKey = null
    phase.value = next
    content.value = ''
    original.value = ''
    version.value = null
    error.value = null
    stale.value = false
  }

  function detach(): void {
    if (phase.value === 'closed') return
    retain('navigation')
    clear('closed')
  }

  function adopt(draftContent: string, base: string, next: WorkingFileVersion): void {
    original.value = base
    content.value = draftContent
    version.value = next
    phase.value = 'editing'
  }

  async function openEditor(): Promise<void> {
    const repo = repoPath.value
    const file = path.value
    if (!editable.value || repo === null || file === null || busy.value) return
    const key = draftKey(repo, file)
    if (!drafts.canOpen(repo, file)) {
      clear('unavailable')
      setFailure(SOURCE_EDIT_COPY.draftLimit)
      return
    }
    clear('loading')
    activeKey = key
    const request = ++generation
    const result = await drafts.read(repo, file, () => request === generation,
      { available: () => !disposed && !busy.value && repoPath.value === repo
          && path.value === file && editable.value,
        run: () => openEditor() })
    if (result.kind === 'superseded') return
    if (result.kind === 'unavailable') {
      setFailure(result.message)
      if (result.draft !== null) {
        adopt(result.draft.content, result.draft.original, result.draft.version)
        stale.value = true
      } else {
        phase.value = 'unavailable'
      }
    } else {
      adopt(result.content, result.original, result.version)
      stale.value = result.stale
      if (result.stale) setFailure(SOURCE_EDIT_COPY.stale)
    }
  }

  async function reload(): Promise<void> {
    if (busy.value || phase.value === 'closed') return
    if (activeKey !== null) discardDraft(activeKey)
    await openEditor()
  }

  function update(next: string): void {
    if (phase.value !== 'editing') return
    if (!drafts.acceptsContent(repoPath.value, path.value, next)) {
      setFailure(SOURCE_EDIT_COPY.tooLarge)
      return
    }
    content.value = next
    if (!stale.value) error.value = null
    retain('edit')
  }

  function cancelEditor(): void {
    if (activeKey !== null) discardDraft(activeKey)
    clear('closed')
  }

  function dismiss(): void {
    if (phase.value === 'unavailable') clear('closed')
  }

  async function submit(): Promise<void> {
    const file = path.value
    const current = version.value
    const key = activeKey
    if (phase.value !== 'editing' || file === null || current === null || key === null) return
    if (!editable.value || !dirty.value) return
    if (!drafts.acceptsContent(repoPath.value, path.value, content.value)) {
      setFailure(SOURCE_EDIT_COPY.tooLarge)
      return
    }
    const request = ++generation
    const text = content.value
    phase.value = 'saving'
    error.value = null
    let failure: IpcError | null = null
    let saved = false
    try {
      failure = await save(file, text, current)
      saved = failure === null
    } catch (reason: unknown) {
      failure = toIpcError(reason, SOURCE_EDIT_COPY.failed)
    }
    if (request !== generation) return
    if (saved) {
      releaseDraft(key, text)
      clear('closed')
      return
    }
    phase.value = 'editing'
    stale.value = failure !== null && Object.hasOwn(RETAIN_COPY, failure.code)
    retain('save')
    error.value = failureMessage(failure)
  }

  const identity = computed(() => JSON.stringify([repoPath.value, path.value, editable.value]))
  watch(identity, () => { detach() }, { flush: 'sync' })
  onScopeDispose(() => {
    disposed = true
    retain('disposal')
  })

  return {
    phase, content, error, version, dirty, busy, stale, draftCount,
    openEditor, cancelEditor, dismiss, reload, submit, update, detach,
  }
}
