import { toIpcError } from '@/utils/ipcError'
import { isByteArray, isRecord } from '@/composables/validation'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { CONFLICT_COPY, NUL_BYTE, TEXT_ENCODING } from '@/constants/conflict'
import type { ConflictCase } from '@/constants/conflict'
import type { ConflictBlob, ConflictHunk, IpcError, MergeConflict } from '@/types/generated/bindings'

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
  seed: string
}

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

export function isMergeConflict(value: unknown): value is MergeConflict {
  return isRecord(value) && typeof value.path === 'string' && value.path.trim().length > 0
    && isNullableBlob(value.ancestor) && isNullableBlob(value.ours) && isNullableBlob(value.theirs)
    && (value.ours !== null || value.theirs !== null)
    && Array.isArray(value.hunks) && value.hunks.every(isConflictHunk)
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

export function conflictRow(conflict: MergeConflict): ConflictRow {
  const binary = !isDecodable(conflict.ancestor) || !isDecodable(conflict.ours) || !isDecodable(conflict.theirs)
    || conflict.hunks.some((hunk) => decodeConflictText(hunk.ours) === null
      || decodeConflictText(hunk.theirs) === null
      || (hunk.ancestor !== null && decodeConflictText(hunk.ancestor) === null))
  const ours = binary ? null : blobText(conflict.ours)
  const theirs = binary ? null : blobText(conflict.theirs)
  return {
    conflict,
    kind: conflictCase(conflict),
    binary,
    ancestor: binary ? null : blobText(conflict.ancestor),
    ours,
    theirs,
    hunks: binary ? [] : conflict.hunks.map(hunkText),
    seed: ours ?? theirs ?? '',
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
