import { DIFF_PRESENTATION_LIMITS, DIFF_SYNTAX_EXTENSIONS, DIFF_SYNTAX_KEYWORDS, UTF16_SINGLE_CODE_UNIT_MAXIMUM } from '@/constants/diffPresentation'
import type { DiffSyntaxKind, DiffSyntaxLanguage } from '@/constants/diffPresentation'
import type { VisibleDiffRow } from '@/composables/useDiffViewport'
import type { DiffHunk, DiffLine } from '@/types/generated/bindings'

export interface DiffTextRange {
  start: number
  end: number
}

export interface DiffSyntaxRange extends DiffTextRange {
  kind: DiffSyntaxKind
}

export interface DiffTextSegment {
  text: string
  syntax: DiffSyntaxKind | null
  changed: boolean
}

interface WordToken extends DiffTextRange {
  text: string
}

function wordTokens(text: string): WordToken[] | null {
  if (text.length > DIFF_PRESENTATION_LIMITS.lineCodeUnits) return null
  const tokens: WordToken[] = []
  for (const match of text.matchAll(/[\p{L}\p{N}_$]+|\s+|[^\p{L}\p{N}_$\s]/gu)) {
    if (tokens.length === DIFF_PRESENTATION_LIMITS.wordTokens) return null
    tokens.push({ text: match[0], start: match.index, end: match.index + match[0].length })
  }
  return tokens
}

export function changedWordRanges(before: string, after: string): readonly [DiffTextRange | null, DiffTextRange | null] {
  const oldTokens = wordTokens(before)
  const newTokens = wordTokens(after)
  if (oldTokens === null || newTokens === null) return [null, null]
  let first = 0
  while (first < oldTokens.length && first < newTokens.length && oldTokens[first]!.text === newTokens[first]!.text) first += 1
  let oldEnd = oldTokens.length
  let newEnd = newTokens.length
  while (oldEnd > first && newEnd > first && oldTokens[oldEnd - 1]!.text === newTokens[newEnd - 1]!.text) {
    oldEnd -= 1
    newEnd -= 1
  }
  const range = (tokens: readonly WordToken[], end: number): DiffTextRange | null => first === end
    ? null : { start: tokens[first]!.start, end: tokens[end - 1]!.end }
  return [range(oldTokens, oldEnd), range(newTokens, newEnd)]
}

function replacementPair(hunk: DiffHunk, index: number): readonly [DiffLine, DiffLine] | null {
  const line = hunk.lines[index]
  if (line === undefined || line.origin === 'context') return null
  const maximum = DIFF_PRESENTATION_LIMITS.replacementLinesPerSide
  let start = index
  while (start > 0 && hunk.lines[start - 1]?.origin !== 'context') {
    if (index - start >= maximum * 2) return null
    start -= 1
  }
  let additionsStart = start
  while (hunk.lines[additionsStart]?.origin === 'deletion') {
    if (additionsStart - start === maximum) return null
    additionsStart += 1
  }
  let end = additionsStart
  while (hunk.lines[end]?.origin === 'addition') {
    if (end - additionsStart === maximum) return null
    end += 1
  }
  const ordinal = index < additionsStart ? index - start : index - additionsStart
  if (index >= end || ordinal >= additionsStart - start || ordinal >= end - additionsStart) return null
  const before = hunk.lines[start + ordinal]
  const after = hunk.lines[additionsStart + ordinal]
  return before === undefined || after === undefined ? null : [before, after]
}

export function visibleWordEmphasis(rows: readonly VisibleDiffRow[]): ReadonlyMap<DiffLine, DiffTextRange | null> {
  const ranges = new Map<DiffLine, DiffTextRange | null>()
  for (const row of rows) {
    for (const [line, index] of [[row.old, row.oldIndex], [row.next, row.nextIndex]] as const) {
      if (line === null || index === null || ranges.has(line)) continue
      ranges.set(line, null)
      const pair = replacementPair(row.hunk, index)
      if (pair === null) continue
      const [before, after] = changedWordRanges(pair[0].content, pair[1].content)
      ranges.set(pair[0], before)
      ranges.set(pair[1], after)
    }
  }
  return ranges
}

export function diffSyntaxLanguage(path: string): DiffSyntaxLanguage | null {
  const filename = path.split('/').at(-1)
  if (filename === undefined || !filename.includes('.')) return null
  const extension = filename.split('.').at(-1)?.toLowerCase()
  return extension !== undefined && Object.prototype.hasOwnProperty.call(DIFF_SYNTAX_EXTENSIONS, extension)
    ? DIFF_SYNTAX_EXTENSIONS[extension]! : null
}

export function diffSyntaxRanges(text: string, language: DiffSyntaxLanguage | null): DiffSyntaxRange[] {
  if (language === null || text.length > DIFF_PRESENTATION_LIMITS.lineCodeUnits) return []
  const ranges: DiffSyntaxRange[] = []
  const code = language === 'javascript' || language === 'rust'
  const keywords = DIFF_SYNTAX_KEYWORDS[language]
  const wordPattern = /[\p{L}_$][\p{L}\p{N}_$]*/uy
  const numberPattern = /(?:0[xX][\da-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d[\d_]*)?)(?:[uif](?:8|16|32|64|128|size))?\b/y
  let cursor = 0
  while (cursor < text.length) {
    if (ranges.length === DIFF_PRESENTATION_LIMITS.syntaxTokens) return []
    const start = cursor
    const character = text[cursor]!
    if (code && text.startsWith('//', cursor) || language === 'config' && character === '#' && (cursor === 0 || /\s/.test(text[cursor - 1]!))) {
      ranges.push({ start, end: text.length, kind: 'comment' })
      break
    }
    if (code && (text.startsWith('/*', cursor) || text.startsWith('*/', cursor))) return []
    if (language === 'javascript' && character === '/') return []
    if (character === '"' || character === "'" && language !== 'json' || character === '`' && language === 'javascript') {
      cursor += 1
      let closed = false
      while (cursor < text.length && text[cursor] !== '\r' && text[cursor] !== '\n') {
        if (text[cursor] === '\\') { cursor += 2; continue }
        if (text[cursor] === character) { cursor += 1; closed = true; break }
        cursor += 1
      }
      if (!closed) return []
      ranges.push({ start, end: cursor, kind: 'string' })
      continue
    }
    wordPattern.lastIndex = cursor
    const word = wordPattern.exec(text)
    if (word !== null) {
      cursor += word[0].length
      if (keywords.has(word[0])) ranges.push({ start, end: cursor, kind: 'keyword' })
      continue
    }
    numberPattern.lastIndex = cursor
    const number = numberPattern.exec(text)
    if (number !== null) {
      cursor += number[0].length
      ranges.push({ start, end: cursor, kind: 'number' })
      continue
    }
    cursor += text.codePointAt(cursor)! > UTF16_SINGLE_CODE_UNIT_MAXIMUM ? 2 : 1
  }
  return ranges
}

export function diffTextSegments(text: string, offset: number, syntax: readonly DiffSyntaxRange[], changed: DiffTextRange | null): DiffTextSegment[] {
  const end = offset + text.length
  const boundaries = new Set([offset, end])
  for (const range of [...syntax, ...(changed === null ? [] : [changed])]) {
    if (range.start > offset && range.start < end) boundaries.add(range.start)
    if (range.end > offset && range.end < end) boundaries.add(range.end)
  }
  const sorted = [...boundaries].sort((left, right) => left - right)
  const result: DiffTextSegment[] = []
  let syntaxIndex = 0
  for (let index = 0; index < sorted.length - 1; index += 1) {
    const start = sorted[index]!
    const segmentEnd = sorted[index + 1]!
    while (syntaxIndex < syntax.length && syntax[syntaxIndex]!.end <= start) syntaxIndex += 1
    const token = syntax[syntaxIndex]
    result.push({
      text: text.slice(start - offset, segmentEnd - offset),
      syntax: token !== undefined && token.start <= start && token.end >= segmentEnd ? token.kind : null,
      changed: changed !== null && changed.start < segmentEnd && changed.end > start,
    })
  }
  return result
}
