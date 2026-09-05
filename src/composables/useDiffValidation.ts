import { DIFF_COPY, DIFF_ORIGINS, MAX_BYTE, MAX_LINE_NUMBER } from '@/constants/diff'
import type { DiffFile } from '@/types/generated/bindings'

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function isLineNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= MAX_LINE_NUMBER
}

function isPath(value: unknown): boolean {
  return value === null || typeof value === 'string'
}

function isDiffLine(value: unknown): boolean {
  if (!isRecord(value) || typeof value.origin !== 'string' || !Object.hasOwn(DIFF_ORIGINS, value.origin)) return false
  const oldLine = value.oldLineno
  const newLine = value.newLineno
  const oldValid = isLineNumber(oldLine) && oldLine > 0
  const newValid = isLineNumber(newLine) && newLine > 0
  const validNumbers = value.origin === 'context'
    ? oldValid && newValid
    : value.origin === 'addition' ? oldLine === null && newValid : oldValid && newLine === null
  return validNumbers && typeof value.content === 'string' && Array.isArray(value.rawContent)
    && value.rawContent.every((byte: unknown) => typeof byte === 'number' && Number.isInteger(byte) && byte >= 0 && byte <= MAX_BYTE)
}

function isDiffHunk(value: unknown): boolean {
  return isRecord(value) && typeof value.header === 'string'
    && isLineNumber(value.oldStart) && isLineNumber(value.oldLines)
    && isLineNumber(value.newStart) && isLineNumber(value.newLines)
    && (value.selection === null || (isRecord(value.selection) && typeof value.selection.id === 'string'))
    && Array.isArray(value.lines) && value.lines.every(isDiffLine)
}

function isDiffFile(value: unknown): boolean {
  return isRecord(value) && isPath(value.oldPath) && isPath(value.newPath)
    && (typeof value.oldPath === 'string' || typeof value.newPath === 'string')
    && typeof value.status === 'string' && Object.hasOwn(DIFF_COPY.statuses, value.status)
    && typeof value.binary === 'boolean' && Array.isArray(value.hunks) && value.hunks.every(isDiffHunk)
}

export function isDiffFileArray(value: unknown): value is DiffFile[] {
  return Array.isArray(value) && value.every(isDiffFile)
}
