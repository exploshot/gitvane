import { shallowReactive } from 'vue'

import { SOURCE_EDIT } from '@/constants/sourceEdit'
import type { WorkingFileVersion } from '@/types/generated/bindings'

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
