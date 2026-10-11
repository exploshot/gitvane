import { toIpcError } from '@/utils/ipcError'
import { isByteArray, isRecord } from '@/composables/validation'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { CONFLICT_COPY, FIRST_LINE_NUMBER, LINE_BREAK, NUL_BYTE, TEXT_ENCODING } from '@/constants/conflict'
import type { ConflictCase } from '@/constants/conflict'
import type { ConflictBlob, ConflictHunk, ConflictOutsideLine, IpcError, MergeConflict } from '@/types/generated/bindings'

export type ConflictLoadState = 'idle' | 'loading' | 'ready' | 'error'

export interface ConflictHunkText {
  ancestor: string | null
  ours: string | null
  theirs: string | null
  oursStart: number
  oursEnd: number
  theirsStart: number
  theirsEnd: number
}

export interface ConflictRow {
  conflict: MergeConflict
  kind: ConflictCase
  binary: boolean
  ancestor: string | null
  ours: string | null
  theirs: string | null
  hunks: ConflictHunkText[]
  editor: ConflictEditorState
  seed: string
}

export type ConflictEditorState =
  | { kind: 'ready'; text: string; ranges: EditorRange[]; oursRanges: EditorRange[]; theirsRanges: EditorRange[];
      oursProvenance: ConflictOutsideLine[]; theirsProvenance: ConflictOutsideLine[] }
  | { kind: 'unavailable' }

interface EditorRange { start: number; end: number }

const decoder = new TextDecoder(TEXT_ENCODING, { fatal: true })
const encoder = new TextEncoder()

function isConflictBlob(value: unknown): value is ConflictBlob {
  return isRecord(value) && typeof value.oid === 'string' && value.oid.trim().length > 0
    && typeof value.mode === 'number' && Number.isSafeInteger(value.mode) && value.mode >= NUL_BYTE
    && isByteArray(value.content)
}

function isNullableBlob(value: unknown): value is ConflictBlob | null {
  return value === null || isConflictBlob(value)
}

function isConflictHunk(value: unknown): value is ConflictHunk {
  if (!isRecord(value) || !(value.ancestor === null || isByteArray(value.ancestor))
    || !isByteArray(value.ours) || !isByteArray(value.theirs)) return false
  const { oursStart, oursEnd, theirsStart, theirsEnd } = value
  if (typeof oursStart !== 'number' || typeof oursEnd !== 'number'
    || typeof theirsStart !== 'number' || typeof theirsEnd !== 'number') return false
  return [oursStart, oursEnd, theirsStart, theirsEnd].every((line) => Number.isSafeInteger(line) && line >= NUL_BYTE)
    && oursEnd >= oursStart && theirsEnd >= theirsStart
}

function isConflictEditor(value: unknown): boolean {
  return value === null || isRecord(value) && isByteArray(value.content)
    && Array.isArray(value.oursProvenance)
    && value.oursProvenance.every((line) => line === 'common' || line === 'ours')
    && Array.isArray(value.theirsProvenance)
    && value.theirsProvenance.every((line) => line === 'common' || line === 'theirs')
    && Array.isArray(value.hunks) && value.hunks.every((hunk) => isRecord(hunk)
      && typeof hunk.startLine === 'number' && typeof hunk.endLine === 'number'
      && Number.isSafeInteger(hunk.startLine) && Number.isSafeInteger(hunk.endLine)
      && hunk.startLine >= NUL_BYTE && hunk.endLine >= NUL_BYTE)
}

export function isMergeConflict(value: unknown): value is MergeConflict {
  return isRecord(value) && typeof value.path === 'string' && value.path.trim().length > 0
    && isNullableBlob(value.ancestor) && isNullableBlob(value.ours) && isNullableBlob(value.theirs)
    && (value.ours !== null || value.theirs !== null)
    && Array.isArray(value.hunks) && value.hunks.every(isConflictHunk)
    && isConflictEditor(value.editor)
}

export function isMergeConflictArray(value: unknown): value is MergeConflict[] {
  return Array.isArray(value) && value.every(isMergeConflict)
    && new Set(value.map((conflict) => conflict.path)).size === value.length
}

export function decodeConflictText(bytes: number[]): string | null {
  if (bytes.includes(NUL_BYTE)) return null
  try {
    return decoder.decode(Uint8Array.from(bytes))
  } catch {
    return null
  }
}

export function encodeConflictText(text: string): number[] {
  return Array.from(encoder.encode(text))
}

export function conflictCase(conflict: MergeConflict): ConflictCase {
  if (conflict.ours === null) return 'deleteModify'
  if (conflict.theirs === null) return 'modifyDelete'
  return conflict.ancestor === null ? 'addAdd' : 'bothModified'
}

function blobText(blob: ConflictBlob | null): string | null {
  return blob === null ? null : decodeConflictText(blob.content)
}

function isDecodable(blob: ConflictBlob | null): boolean {
  return blob === null || blobText(blob) !== null
}

function hunkText(hunk: ConflictHunk): ConflictHunkText {
  return {
    ancestor: hunk.ancestor === null ? null : decodeConflictText(hunk.ancestor),
    ours: decodeConflictText(hunk.ours),
    theirs: decodeConflictText(hunk.theirs),
    oursStart: hunk.oursStart,
    oursEnd: hunk.oursEnd,
    theirsStart: hunk.theirsStart,
    theirsEnd: hunk.theirsEnd,
  }
}

function validatedRanges(text: string, ranges: { startLine: number; endLine: number }[],
  hunks: ConflictHunkText[], side: 'ours' | 'theirs'): EditorRange[] | null {
  if (ranges.length !== hunks.length) return null
  const offsets = [NUL_BYTE]
  for (let index = NUL_BYTE; index < text.length; index++) {
    if (text[index] === LINE_BREAK) offsets.push(index + FIRST_LINE_NUMBER)
  }
  const lineCount = text.length === NUL_BYTE ? NUL_BYTE
    : text.endsWith(LINE_BREAK) ? offsets.length - FIRST_LINE_NUMBER : offsets.length
  const result: EditorRange[] = []
  let previousEnd = NUL_BYTE
  for (let index = NUL_BYTE; index < hunks.length; index++) {
    const range = ranges[index]
    const hunk = hunks[index]
    if (range === undefined || hunk === undefined || hunk[side] === null
      || range.startLine > range.endLine || range.endLine > lineCount) return null
    const start = offsets[range.startLine] ?? (range.startLine === offsets.length ? text.length : null)
    const end = offsets[range.endLine] ?? (range.endLine === offsets.length ? text.length : null)
    if (start === null || end === null || start < previousEnd || text.slice(start, end) !== hunk[side]) return null
    result.push({ start, end })
    previousEnd = end
  }
  return result
}

function editorState(conflict: MergeConflict, hunks: ConflictHunkText[]): ConflictEditorState {
  const editor = conflict.editor
  if (editor === null) return { kind: 'unavailable' }
  const text = decodeConflictText(editor.content)
  const ours = blobText(conflict.ours)
  const theirs = blobText(conflict.theirs)
  if (text === null) return { kind: 'unavailable' }
  const ranges = validatedRanges(text, editor.hunks, hunks, 'ours')
  const oursRanges = ours === null ? hunks.map(() => ({ start: NUL_BYTE, end: NUL_BYTE }))
    : validatedRanges(ours, hunks.map((hunk) => ({ startLine: hunk.oursStart, endLine: hunk.oursEnd })), hunks, 'ours')
  const theirsRanges = theirs === null ? hunks.map(() => ({ start: NUL_BYTE, end: NUL_BYTE }))
    : validatedRanges(theirs, hunks.map((hunk) => ({ startLine: hunk.theirsStart, endLine: hunk.theirsEnd })), hunks, 'theirs')
  const lineCount = (content: string | null) => content === null || content.length === NUL_BYTE ? NUL_BYTE
    : content.split(LINE_BREAK).length - (content.endsWith(LINE_BREAK) ? FIRST_LINE_NUMBER : NUL_BYTE)
  if (ranges === null || oursRanges === null || theirsRanges === null
    || editor.oursProvenance.length !== lineCount(ours)
    || editor.theirsProvenance.length !== lineCount(theirs)) return { kind: 'unavailable' }
  return { kind: 'ready', text, ranges, oursRanges, theirsRanges,
    oursProvenance: editor.oursProvenance, theirsProvenance: editor.theirsProvenance }
}

export function conflictRow(conflict: MergeConflict): ConflictRow {
  const binary = !isDecodable(conflict.ancestor) || !isDecodable(conflict.ours) || !isDecodable(conflict.theirs)
    || conflict.hunks.some((hunk) => decodeConflictText(hunk.ours) === null
      || decodeConflictText(hunk.theirs) === null
      || (hunk.ancestor !== null && decodeConflictText(hunk.ancestor) === null))
  const ours = binary ? null : blobText(conflict.ours)
  const theirs = binary ? null : blobText(conflict.theirs)
  const hunks = binary ? [] : conflict.hunks.map(hunkText)
  const editor = binary ? { kind: 'unavailable' as const } : editorState(conflict, hunks)
  return {
    conflict,
    kind: conflictCase(conflict),
    binary,
    ancestor: binary ? null : blobText(conflict.ancestor),
    ours,
    theirs,
    hunks,
    editor,
    seed: editor.kind === 'ready' ? editor.text : '',
  }
}

export function retainPaths<T>(source: Record<string, T>, paths: ReadonlySet<string>): Record<string, T> {
  return Object.fromEntries(Object.entries(source).filter(([path]) => paths.has(path)))
}

export function conflictError(reason: unknown): IpcError {
  if (isRecord(reason) && typeof reason.code === 'string' && typeof reason.message === 'string') {
    return { code: isIpcErrorCode(reason.code) ? reason.code : 'ipc', message: reason.message }
  }
  return toIpcError(reason, CONFLICT_COPY.loadFailed)
}
