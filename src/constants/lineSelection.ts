import type { DiffHunk, HunkLineSelection } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const LINE_SELECTION_COPY = {
  select: 'Select changed line',
  selected: (count: number) => `${pluralize(count, 'line')} selected`,
  clear: 'Clear line selection',
  stage: 'Stage selected lines',
  unstage: 'Unstage selected lines',
  discard: 'Discard selected lines',
  confirm: 'Permanently discard selected lines',
} as const

export function validHunkLines(hunk: DiffHunk, lines: HunkLineSelection): boolean {
  if (lines.kind === 'wholeHunk') return true
  if (lines.kind !== 'lines' || lines.lineIndices.length === 0) return false
  const unique = new Set(lines.lineIndices)
  return unique.size === lines.lineIndices.length && lines.lineIndices.every(index =>
    Number.isInteger(index) && index >= 0 && index < hunk.lines.length
      && hunk.lines[index]!.origin !== 'context')
}

export function copyHunkLines(lines: HunkLineSelection): HunkLineSelection {
  return lines.kind === 'wholeHunk' ? { kind: 'wholeHunk' }
    : { kind: 'lines', lineIndices: [...lines.lineIndices] }
}
