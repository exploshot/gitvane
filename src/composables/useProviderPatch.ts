import { MAX_LINE_NUMBER } from '@/constants/diff'
import type { DiffHunk, DiffLine, DiffLineOrigin } from '@/types/generated/bindings'

const HUNK_HEADER = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/
const NO_NEWLINE_MARKER = '\\'

function toRawContent(content: string): number[] {
  return Array.from(new TextEncoder().encode(content))
}

function pushLine(lines: DiffLine[], origin: DiffLineOrigin, oldLineno: number | null, newLineno: number | null, content: string): void {
  lines.push({ origin, oldLineno, newLineno, content, rawContent: toRawContent(content) })
}

function stripTrailingNewline(lines: DiffLine[]): void {
  const last = lines.at(-1)
  if (last === undefined || !last.content.endsWith('\n')) return
  const content = last.content.slice(0, -1)
  lines[lines.length - 1] = { ...last, content, rawContent: toRawContent(content) }
}

// see NGG-231: provider patches are untrusted text, parsed defensively —
// a malformed hunk header is skipped rather than throwing.
export function parseProviderPatch(patch: string | null): DiffHunk[] {
  if (patch === null || patch.length === 0) return []
  const hunks: DiffHunk[] = []
  const rows = patch.split('\n')
  let index = 0
  while (index < rows.length) {
    const header = rows[index]!
    const match = HUNK_HEADER.exec(header)
    if (match === null) { index += 1; continue }
    const oldStart = Number(match[1])
    const oldLines = match[2] === undefined ? 1 : Number(match[2])
    const newStart = Number(match[3])
    const newLines = match[4] === undefined ? 1 : Number(match[4])
    if (![oldStart, oldLines, newStart, newLines].every(Number.isSafeInteger)
      || oldStart > MAX_LINE_NUMBER || newStart > MAX_LINE_NUMBER
      || oldLines > MAX_LINE_NUMBER || newLines > MAX_LINE_NUMBER) { index += 1; continue }
    const lines: DiffLine[] = []
    let oldCursor = oldStart
    let newCursor = newStart
    let valid = true
    index += 1
    while (index < rows.length && HUNK_HEADER.exec(rows[index]!) === null) {
      const row = rows[index]!
      if (row.length === 0) {
        if (index === rows.length - 1) { index += 1; break }
        valid = false
        index += 1
        continue
      }
      const marker = row.charAt(0)
      if (row === `${NO_NEWLINE_MARKER} No newline at end of file`) {
        if (lines.length === 0) valid = false
        else stripTrailingNewline(lines)
        index += 1
        continue
      }
      const content = `${row.slice(1)}\n`
      if (marker === '+') { pushLine(lines, 'addition', null, newCursor, content); newCursor += 1 }
      else if (marker === '-') { pushLine(lines, 'deletion', oldCursor, null, content); oldCursor += 1 }
      else if (marker === ' ') { pushLine(lines, 'context', oldCursor, newCursor, content); oldCursor += 1; newCursor += 1 }
      else valid = false
      index += 1
    }
    if (valid && oldCursor - oldStart === oldLines && newCursor - newStart === newLines) {
      hunks.push({ selection: null, header, oldStart, oldLines, newStart, newLines, lines })
    }
  }
  return hunks
}
