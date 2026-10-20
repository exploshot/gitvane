import { shallowReactive } from 'vue'
import { defineStore } from 'pinia'

import { SOURCE_EDIT, SOURCE_EDIT_COPY, SOURCE_UNAVAILABLE_COPY } from '@/constants/sourceEdit'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import { errorMessage } from '@/utils/ipcError'
import { isRecord } from '@/composables/validation'
import type { WorkingFileRead, WorkingFileVersion } from '@/types/generated/bindings'

const OID_PATTERN = /^[0-9a-f]{40}$/
const MAXIMUM_MODE = 0o7777
const EDITOR_FAILURE_SCOPE = 'editor'

type EditorRead =
  | { kind: 'editable'; content: string; original: string; version: WorkingFileVersion; stale: boolean }
  | { kind: 'unavailable'; message: string; draft: WorkingFileDraft | null }
  | { kind: 'superseded' }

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

function sameVersion(left: WorkingFileVersion, right: WorkingFileVersion): boolean {
  return left.scope === right.scope && left.identity === right.identity
    && left.blobOid === right.blobOid && left.mode === right.mode
}

function publishEditorFailure(repoPath: string | null, path: string | null, message: string,
  retry?: { available: () => boolean; run: () => Promise<void> }): void {
  useMessagesStore().add({ key: JSON.stringify([repoPath, path, EDITOR_FAILURE_SCOPE]),
    severity: 'error', source: SOURCE_EDIT_COPY.label, text: message,
    action: retry === undefined ? undefined : { label: BACKGROUND_TASK_COPY.retry,
      identity: JSON.stringify([repoPath, path, EDITOR_FAILURE_SCOPE]),
      disabled: () => !retry.available(), run: retry.run } })
}

export interface WorkingFileDraft {
  content: string
  original: string
  version: WorkingFileVersion
}

const drafts = shallowReactive(new Map<string, WorkingFileDraft>())

export function draftKey(repoPath: string, path: string): string {
  return JSON.stringify([repoPath, path])
}

export function readDraft(key: string): WorkingFileDraft | undefined {
  return drafts.get(key)
}

export function canOpenDraft(key: string): boolean {
  return drafts.has(key) || drafts.size < SOURCE_EDIT.maximumDrafts
}

export function writeDraft(key: string, draft: WorkingFileDraft): boolean {
  if (!canOpenDraft(key) || new TextEncoder().encode(draft.content).length > SOURCE_EDIT.maximumBytes) return false
  drafts.set(key, draft)
  return true
}

export function discardDraft(key: string): void {
  drafts.delete(key)
}

export function releaseDraft(key: string, content: string): void {
  if (drafts.get(key)?.content === content) drafts.delete(key)
}

export function workingFileDraftCount(): number {
  return drafts.size
}

export function resetWorkingFileDrafts(): void {
  drafts.clear()
}

export const useWorkingFileDraftsStore = defineStore('workingFileDrafts', {
  state: () => ({}),
  actions: {
    canOpen(repoPath: string, path: string): boolean {
      if (canOpenDraft(draftKey(repoPath, path))) return true
      publishEditorFailure(repoPath, path, SOURCE_EDIT_COPY.draftLimit)
      return false
    },
    acceptsContent(repoPath: string | null, path: string | null, content: string): boolean {
      if (new TextEncoder().encode(content).length <= SOURCE_EDIT.maximumBytes) return true
      publishEditorFailure(repoPath, path, SOURCE_EDIT_COPY.tooLarge)
      return false
    },
    retain(repoPath: string | null, path: string | null, key: string, draft: WorkingFileDraft,
      publish: boolean): string | null {
      if (draft.content === draft.original) {
        discardDraft(key)
        return null
      }
      const failure = new TextEncoder().encode(draft.content).length > SOURCE_EDIT.maximumBytes
        ? SOURCE_EDIT_COPY.tooLarge : writeDraft(key, draft) ? null : SOURCE_EDIT_COPY.draftLimit
      if (failure !== null && publish) publishEditorFailure(repoPath, path, failure)
      if (failure !== null && failure === SOURCE_EDIT_COPY.tooLarge) discardDraft(key)
      return failure
    },
    async read(repoPath: string, path: string, isCurrent: () => boolean,
      retry?: () => Promise<void>): Promise<EditorRead> {
      const key = draftKey(repoPath, path)
      const retryAction = retry === undefined ? undefined : { available: isCurrent, run: retry }
      try {
        const result = await commands.readWorkingFile(repoPath, path)
        if (!isCurrent()) return { kind: 'superseded' }
        if (result.status === 'error') {
          publishEditorFailure(repoPath, path, result.error.message, retryAction)
          return { kind: 'unavailable', message: result.error.message, draft: null }
        }
        const data: unknown = result.data
        if (!isWorkingFileRead(data, path)) {
          publishEditorFailure(repoPath, path, SOURCE_EDIT_COPY.invalid, retryAction)
          return { kind: 'unavailable', message: SOURCE_EDIT_COPY.invalid, draft: null }
        }
        const draft = readDraft(key)
        if (data.kind === 'unavailable') {
          const message = SOURCE_UNAVAILABLE_COPY[data.reason]
          publishEditorFailure(repoPath, path, message, retryAction)
          return { kind: 'unavailable', message, draft: draft ?? null }
        }
        if (draft === undefined || sameVersion(draft.version, data.version)) {
          useMessagesStore().dismissKey(JSON.stringify([repoPath, path, EDITOR_FAILURE_SCOPE]))
          return { kind: 'editable', content: draft?.content ?? data.content,
            original: data.content, version: data.version, stale: false }
        }
        publishEditorFailure(repoPath, path, SOURCE_EDIT_COPY.stale, retryAction)
        return { kind: 'editable', content: draft.content, original: draft.original,
          version: draft.version, stale: true }
      } catch (reason: unknown) {
        if (!isCurrent()) return { kind: 'superseded' }
        const message = errorMessage(reason, SOURCE_EDIT_COPY.failed)
        publishEditorFailure(repoPath, path, message, retryAction)
        return { kind: 'unavailable', message, draft: null }
      }
    },
  },
})
