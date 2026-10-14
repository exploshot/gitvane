import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

import { errorMessage, toIpcError } from '@/utils/ipcError'
import { isRecord } from '@/composables/validation'
import { SOURCE_EDIT, SOURCE_EDIT_COPY, SOURCE_UNAVAILABLE_COPY } from '@/constants/sourceEdit'
import {
  canOpenDraft, discardDraft, draftKey, readDraft, releaseDraft, workingFileDraftCount, writeDraft,
} from '@/stores/workingFileDrafts'
import { commands } from '@/api/ipcCommands'
import { useMessagesStore } from '@/stores/messages'
import type {
  IpcError, WorkingFileRead, WorkingFileSave, WorkingFileVersion,
} from '@/types/generated/bindings'

const OID_PATTERN = /^[0-9a-f]{40}$/
const MAXIMUM_MODE = 0o7777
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

export function isWorkingFileVersion(value: unknown): value is WorkingFileVersion {
  return isRecord(value) && typeof value.blobOid === 'string' && OID_PATTERN.test(value.blobOid)
    && typeof value.scope === 'string' && OID_PATTERN.test(value.scope)
    && typeof value.identity === 'string' && OID_PATTERN.test(value.identity)
    && typeof value.mode === 'number' && Number.isInteger(value.mode)
    && value.mode >= 0 && value.mode <= MAXIMUM_MODE
}

export function isWorkingFileRead(value: unknown, path: string): value is WorkingFileRead {
  if (!isRecord(value) || value.path !== path) return false
  if (value.kind === 'editable') {
    return typeof value.content === 'string' && isWorkingFileVersion(value.version)
  }
  return value.kind === 'unavailable' && typeof value.reason === 'string'
    && Object.hasOwn(SOURCE_UNAVAILABLE_COPY, value.reason)
}

export function isWorkingFileSave(value: unknown, path: string): value is WorkingFileSave {
  return isRecord(value) && value.path === path && isWorkingFileVersion(value.version)
}

function sameVersion(left: WorkingFileVersion, right: WorkingFileVersion): boolean {
  return left.scope === right.scope && left.identity === right.identity
    && left.blobOid === right.blobOid && left.mode === right.mode
}

function byteLength(text: string): number {
  return new TextEncoder().encode(text).length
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
  const messages = useMessagesStore()
  let activeKey: string | null = null
  let generation = 0

  const busy = computed(() => phase.value === 'loading' || phase.value === 'saving')
  const dirty = computed(() => version.value !== null && content.value !== original.value)
  const draftCount = computed(() => workingFileDraftCount())

  function publishFailure(message: string): void {
    error.value = message
    messages.add({
      key: JSON.stringify([repoPath.value, path.value, 'editor', message]),
      severity: 'error', source: SOURCE_EDIT_COPY.label, text: message,
    })
  }

  function retain(origin: RetainOrigin): string | null {
    if (activeKey === null || version.value === null) return null
    if (content.value === original.value) {
      discardDraft(activeKey)
      return null
    }
    let failure: string | null = null
    if (byteLength(content.value) > SOURCE_EDIT.maximumBytes) {
      discardDraft(activeKey)
      failure = SOURCE_EDIT_COPY.tooLarge
    } else {
      const draft = { content: content.value, original: original.value, version: version.value }
      if (!writeDraft(activeKey, draft)) failure = SOURCE_EDIT_COPY.draftLimit
    }
    if (failure !== null) {
      error.value = failure
      if (origin === 'edit') publishFailure(failure)
    }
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
    const failure = retain('navigation')
    if (failure !== null) publishFailure(failure)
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
    if (!canOpenDraft(key)) {
      clear('unavailable')
      publishFailure(SOURCE_EDIT_COPY.draftLimit)
      return
    }
    clear('loading')
    activeKey = key
    const request = ++generation
    try {
      const result = await commands.readWorkingFile(repo, file)
      if (request !== generation) return
      if (result.status === 'error') {
        publishFailure(result.error.message)
        phase.value = 'unavailable'
        return
      }
      const data: unknown = result.data
      if (!isWorkingFileRead(data, file)) {
        publishFailure(SOURCE_EDIT_COPY.invalid)
        phase.value = 'unavailable'
        return
      }
      const draft = readDraft(key)
      if (data.kind === 'unavailable') {
        publishFailure(SOURCE_UNAVAILABLE_COPY[data.reason])
        if (draft === undefined) {
          phase.value = 'unavailable'
        } else {
          adopt(draft.content, draft.original, draft.version)
          stale.value = true
        }
        return
      }
      if (draft === undefined || sameVersion(draft.version, data.version)) {
        adopt(draft?.content ?? data.content, data.content, data.version)
        return
      }
      adopt(draft.content, draft.original, draft.version)
      stale.value = true
      publishFailure(SOURCE_EDIT_COPY.stale)
    } catch (reason: unknown) {
      if (request !== generation) return
      publishFailure(errorMessage(reason, SOURCE_EDIT_COPY.failed))
      phase.value = 'unavailable'
    }
  }

  async function reload(): Promise<void> {
    if (busy.value || phase.value === 'closed') return
    if (activeKey !== null) discardDraft(activeKey)
    await openEditor()
  }

  function update(next: string): void {
    if (phase.value !== 'editing') return
    if (byteLength(next) > SOURCE_EDIT.maximumBytes) {
      publishFailure(SOURCE_EDIT_COPY.tooLarge)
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
    if (byteLength(content.value) > SOURCE_EDIT.maximumBytes) {
      publishFailure(SOURCE_EDIT_COPY.tooLarge)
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
    const failure = retain('disposal')
    if (failure !== null) publishFailure(failure)
  })

  return {
    phase, content, error, version, dirty, busy, stale, draftCount,
    openEditor, cancelEditor, dismiss, reload, submit, update, detach,
  }
}
