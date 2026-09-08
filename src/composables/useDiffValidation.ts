import { isDiffContext } from '@/composables/useDiffContext'
import { DIFF_COPY, DIFF_ORIGINS, MAX_BYTE, MAX_LINE_NUMBER } from '@/constants/diff'
import { DIFF_VALIDATION } from '@/constants/diffValidation'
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

function isDiffLineShape(value: unknown): value is Record<string, unknown> & { rawContent: unknown[] } {
  if (!isRecord(value) || typeof value.origin !== 'string' || !Object.hasOwn(DIFF_ORIGINS, value.origin)) return false
  const oldLine = value.oldLineno
  const newLine = value.newLineno
  const oldValid = isLineNumber(oldLine) && oldLine > 0
  const newValid = isLineNumber(newLine) && newLine > 0
  const validNumbers = value.origin === 'context'
    ? oldValid && newValid
    : value.origin === 'addition' ? oldLine === null && newValid : oldValid && newLine === null
  return validNumbers && typeof value.content === 'string' && Array.isArray(value.rawContent)
}

function isByte(byte: unknown): boolean {
  return typeof byte === 'number' && Number.isInteger(byte) && byte >= 0 && byte <= MAX_BYTE
}

function isDiffLine(value: unknown): boolean {
  return isDiffLineShape(value) && value.rawContent.every(isByte)
}

function isSelection(value: unknown): boolean {
  if (value === null) return true
  if (!isRecord(value) || typeof value.id !== 'string' || !isRecord(value.lines)) return false
  if (value.lines.kind === 'wholeHunk') return true
  return value.lines.kind === 'lines' && Array.isArray(value.lines.lineIndices)
    && value.lines.lineIndices.length > 0 && value.lines.lineIndices.every(isLineNumber)
    && new Set(value.lines.lineIndices).size === value.lines.lineIndices.length
}

function isDiffHunk(value: unknown): boolean {
  return isRecord(value) && typeof value.header === 'string'
    && isLineNumber(value.oldStart) && isLineNumber(value.oldLines)
    && isLineNumber(value.newStart) && isLineNumber(value.newLines)
    && isSelection(value.selection)
    && Array.isArray(value.lines) && value.lines.every(isDiffLine)
}

function isDiffFile(value: unknown): boolean {
  return isRecord(value) && isPath(value.oldPath) && isPath(value.newPath)
    && (typeof value.oldPath === 'string' || typeof value.newPath === 'string')
    && typeof value.status === 'string' && Object.hasOwn(DIFF_COPY.statuses, value.status)
    && (value.context === null || isDiffContext(value.context))
    && (value.contextUnavailableReason === null || typeof value.contextUnavailableReason === 'string')
    && typeof value.binary === 'boolean' && Array.isArray(value.hunks) && value.hunks.every(isDiffHunk)
}

export function isDiffFileArray(value: unknown): value is DiffFile[] {
  return Array.isArray(value) && value.every(isDiffFile)
}

export async function validateDiffFiles(value: unknown, current: () => boolean): Promise<boolean> {
  if (!Array.isArray(value)) return false
  let budget = DIFF_VALIDATION.workPerYield
  async function yieldToUi(): Promise<void> {
    await new Promise<void>(resolve => setTimeout(resolve, 0))
    budget = DIFF_VALIDATION.workPerYield
  }
  for (const file of value) {
    if (!current() || !isRecord(file) || !isDiffFile({ ...file, hunks: [] }) || !Array.isArray(file.hunks)) return false
    for (const hunk of file.hunks) {
      if (!isRecord(hunk) || !isDiffHunk({ ...hunk, lines: [] }) || !Array.isArray(hunk.lines)) return false
      for (const line of hunk.lines) {
        if (!isDiffLineShape(line)) return false
        for (let offset = 0; offset < line.rawContent.length; offset += DIFF_VALIDATION.byteChunk) {
          const end = Math.min(offset + DIFF_VALIDATION.byteChunk, line.rawContent.length)
          for (let index = offset; index < end; index += 1) {
            if (!isByte(line.rawContent[index])) return false
          }
          budget -= end - offset
          if (budget <= 0) {
            await yieldToUi()
            if (!current()) return false
          }
        }
        budget -= DIFF_VALIDATION.lineCost
        if (budget <= 0) {
          await yieldToUi()
          if (!current()) return false
        }
      }
      budget -= DIFF_VALIDATION.lineCost
      if (budget <= 0) {
        await yieldToUi()
        if (!current()) return false
      }
    }
    budget -= DIFF_VALIDATION.lineCost
    if (budget <= 0) {
      await yieldToUi()
      if (!current()) return false
    }
  }
  return current()
}
