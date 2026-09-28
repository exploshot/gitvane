import { describe, expect, it } from 'vitest'

import { changedWordRanges, diffSyntaxLanguage, diffSyntaxRanges, diffTextSegments, visibleWordEmphasis } from '@/composables/diffPresentation'
import { diffSpans, visibleDiffRows } from '@/composables/useDiffViewport'
import type { DiffSpan } from '@/composables/useDiffViewport'
import { DIFF_PRESENTATION_LIMITS } from '@/constants/diffPresentation'
import type { DiffSyntaxLanguage } from '@/constants/diffPresentation'
import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import type { DiffLine } from '@/types/generated/bindings'

function changedLine(content: string, origin: 'addition' | 'deletion'): DiffLine {
  return { origin, content, rawContent: [...new TextEncoder().encode(content)], oldLineno: origin === 'deletion' ? 1 : null, newLineno: origin === 'addition' ? 1 : null }
}

describe('diffPresentation', () => {
  it('emphasizes changed words without splitting Unicode or shared punctuation and CRLF', () => {
    const before = 'const café = "🙂 old";\r\n'
    const after = 'const café = "🙂 new";\r\n'
    const [oldRange, newRange] = changedWordRanges(before, after)
    expect(oldRange).not.toBeNull()
    expect(newRange).not.toBeNull()
    expect(before.slice(oldRange!.start, oldRange!.end)).toBe('old')
    expect(after.slice(newRange!.start, newRange!.end)).toBe('new')
    expect(changedWordRanges(before, before)).toEqual([null, null])
  })

  it('treats insertion-only and deletion-only text as one-sided changes', () => {
    const [before, after] = changedWordRanges('name();\n', 'name(value);\n')
    expect(before).toBeNull()
    expect(after).toEqual({ start: 5, end: 10 })
    expect(changedWordRanges('name(value);\n', 'name();\n')).toEqual([after, null])
  })

  it('keeps over-budget lines and token populations as undecorated text', () => {
    const long = 'x'.repeat(DIFF_PRESENTATION_LIMITS.lineCodeUnits + 1)
    const tokens = 'a '.repeat(DIFF_PRESENTATION_LIMITS.wordTokens)
    expect(long.length).toBeGreaterThan(DIFF_PRESENTATION_LIMITS.lineCodeUnits)
    expect(changedWordRanges(long, `${long}y`)).toEqual([null, null])
    expect(changedWordRanges(tokens, `${tokens}b`)).toEqual([null, null])
    expect(diffSyntaxRanges(long, 'javascript')).toEqual([])
    const manySyntaxTokens = 'true '.repeat(DIFF_PRESENTATION_LIMITS.syntaxTokens + 1)
    expect(diffSyntaxRanges(manySyntaxTokens, 'javascript')).toEqual([])
  })

  it.each(['unified', 'split'] as const)('pairs adjacent replacement runs consistently in %s mode', mode => {
    const lines = [changedLine('const first = 1;\n', 'deletion'), changedLine('const second = 2;\n', 'deletion'), changedLine('const first = 3;\n', 'addition')]
    const hunk = { ...mixedHunk, lines }
    const spans = [...diffSpans([hunk], mode)].filter((span): span is DiffSpan => span !== null)
    const rows = visibleDiffRows(spans, 0, 10)
    expect(rows.length).toBeGreaterThan(1)
    const emphasis = visibleWordEmphasis(rows)
    expect(emphasis.get(lines[0]!)).toEqual({ start: 14, end: 15 })
    expect(emphasis.get(lines[2]!)).toEqual({ start: 14, end: 15 })
    expect(emphasis.get(lines[1]!)).toBeNull()
  })

  it('bounds source reads for a visible line inside an oversized replacement run', () => {
    let reads = 0
    const source = Array.from({ length: 10_000 }, () => changedLine('removed\n', 'deletion'))
    const lines = new Proxy(source, { get(target, property, receiver) {
      if (typeof property === 'string' && /^\d+$/.test(property)) reads += 1
      return Reflect.get(target, property, receiver)
    } })
    const hunk = { ...mixedHunk, lines }
    const spans = [...diffSpans([hunk], 'unified')].filter((span): span is DiffSpan => span !== null)
    const rows = visibleDiffRows(spans, 5000, 5001)
    expect(rows).toHaveLength(1)
    reads = 0
    const emphasis = visibleWordEmphasis(rows)
    expect(emphasis.size).toBe(1)
    expect([...emphasis.values()]).toEqual([null])
    expect(reads).toBeGreaterThan(0)
    expect(reads).toBeLessThan(DIFF_PRESENTATION_LIMITS.replacementLinesPerSide * 3)
  })

  it.each([
    { language: 'javascript', text: 'const url = "https://host/#tag"; // note\r\n', keyword: 'const', string: '"https://host/#tag"', comment: '// note\r\n' },
    { language: 'rust', text: 'let value = "// text"; // note\n', keyword: 'let', string: '"// text"', comment: '// note\n' },
    { language: 'config', text: 'enabled: true # note\n', keyword: 'true', string: null, comment: '# note\n' },
    { language: 'json', text: '{"enabled": true, "count": 42}\r\n', keyword: 'true', string: '"enabled"', comment: null },
  ] satisfies { language: DiffSyntaxLanguage; text: string; keyword: string; string: string | null; comment: string | null }[])('preserves text while coloring conservative $language tokens', ({ language, text, keyword, string, comment }) => {
    const ranges = diffSyntaxRanges(text, language)
    expect(ranges.length).toBeGreaterThan(0)
    expect(ranges.filter(range => range.kind === 'keyword').map(range => text.slice(range.start, range.end))).toContain(keyword)
    if (string !== null) expect(ranges.filter(range => range.kind === 'string').map(range => text.slice(range.start, range.end))).toContain(string)
    expect(ranges.filter(range => range.kind === 'comment').map(range => text.slice(range.start, range.end))).toEqual(comment === null ? [] : [comment])
    expect(diffTextSegments(text, 0, ranges, null).map(segment => segment.text).join('')).toBe(text)
  })

  it('does not recognize comment markers inside quoted text or numbers within identifiers', () => {
    const text = 'const item123 = "// # 42";\n'
    const ranges = diffSyntaxRanges(text, 'javascript')
    expect(ranges.length).toBeGreaterThan(0)
    expect(ranges.map(range => range.kind)).toEqual(['keyword', 'string'])
    expect(diffSyntaxRanges('key: foo#bar\n', 'config')).toEqual([])
    expect(diffSyntaxRanges('const pattern = /[/*]/;\n', 'javascript')).toEqual([])
  })

  it('uses plain text for unsupported mixed-language files and uncertain multiline tokens', () => {
    expect(diffSyntaxLanguage('source/config.TOML')).toBe('config')
    expect(diffSyntaxLanguage('component.vue')).toBeNull()
    expect(diffSyntaxLanguage('component.tsx')).toBeNull()
    expect(diffSyntaxLanguage('notes.md')).toBeNull()
    expect(diffSyntaxRanges('const title = "unfinished\n', 'javascript')).toEqual([])
    expect(diffSyntaxRanges('let value = /* uncertain */ true;\n', 'rust')).toEqual([])
  })

  it.each(['constructor', '__proto__', 'toString', 'hasOwnProperty'])('keeps inherited-looking extension %s plain', extension => {
    const language = diffSyntaxLanguage(`file.${extension}`)
    expect(language).toBeNull()
    expect(diffSyntaxRanges('const value = 42;\n', language)).toEqual([])
  })
})
