import { describe, expect, it } from 'vitest'

import { MAX_LINE_NUMBER } from '@/constants/diff'
import { parseProviderPatch } from '@/composables/useProviderPatch'

describe('parseProviderPatch', () => {
  it('returns an empty hunk list for a null or empty patch', () => {
    expect(parseProviderPatch(null)).toEqual([])
    expect(parseProviderPatch('')).toEqual([])
  })

  it('classifies context, addition and deletion lines with correct line numbers', () => {
    const patch = '@@ -8,3 +8,3 @@ fn example()\n before\n-removed\n+added\n after\n'
    const hunks = parseProviderPatch(patch)
    expect(hunks).toHaveLength(1)
    const [hunk] = hunks
    expect(hunk!.header).toBe('@@ -8,3 +8,3 @@ fn example()')
    expect(hunk!.oldStart).toBe(8)
    expect(hunk!.newStart).toBe(8)
    expect(hunk!.lines.map(line => [line.origin, line.oldLineno, line.newLineno, line.content])).toEqual([
      ['context', 8, 8, 'before\n'],
      ['deletion', 9, null, 'removed\n'],
      ['addition', null, 9, 'added\n'],
      ['context', 10, 10, 'after\n'],
    ])
  })

  it('rejects unexpected line prefixes without shifting valid hunk anchors', () => {
    const patch = [
      '@@ -1,2 +1,2 @@',
      '?malformed',
      ' real',
      '@@ -8,1 +8,1 @@',
      ' context',
    ].join('\n')

    expect(patch.split('\n').filter(row => row.startsWith('@@ '))).toHaveLength(2)
    const hunks = parseProviderPatch(patch)

    expect(hunks).toHaveLength(1)
    expect(hunks[0]!.oldStart).toBe(8)
    expect(hunks[0]!.lines[0]!.oldLineno).toBe(8)
  })

  it('rejects hunks whose consumed lines do not match the header counts', () => {
    const patch = [
      '@@ -1,2 +1,2 @@',
      '-removed',
      '+added',
      '@@ -8,1 +8,1 @@',
      '-old',
      '+new',
    ].join('\n')

    expect(patch.split('\n').filter(row => row.startsWith('@@ '))).toHaveLength(2)
    const hunks = parseProviderPatch(patch)

    expect(hunks).toHaveLength(1)
    expect(hunks[0]!.oldStart).toBe(8)
  })

  it('rejects hunk ranges that produce zero or out-of-range line numbers', () => {
    expect(parseProviderPatch('@@ -0,0 +0,1 @@\n+x')).toEqual([])
    expect(parseProviderPatch('@@ -0,1 +1,0 @@\n-x')).toEqual([])
    expect(parseProviderPatch(`@@ -1,0 +${MAX_LINE_NUMBER},2 @@\n+x\n+y`)).toEqual([])
  })

  it('rejects malformed no-newline markers', () => {
    expect(parseProviderPatch('@@ -1 +1 @@\n-old\n+new\n\\ No newline at end of file forged\n')).toEqual([])
    expect(parseProviderPatch('@@ -1,0 +1,1 @@\n\\ No newline at end of file\n+new\n')).toEqual([])
  })

  it('defaults omitted hunk-header counts to one line', () => {
    const hunks = parseProviderPatch('@@ -8 +8 @@\n-removed\n+added\n')
    expect(hunks).toHaveLength(1)
    expect(hunks[0]).toMatchObject({ oldStart: 8, oldLines: 1, newStart: 8, newLines: 1 })
  })

  it('strips the trailing newline before a "no newline at end of file" marker', () => {
    const patch = '@@ -1,1 +1,1 @@\n-old\n+new\n\\ No newline at end of file\n'
    const hunks = parseProviderPatch(patch)
    const last = hunks[0]!.lines.at(-1)!
    expect(last.content).toBe('new')
    expect(last.rawContent).toEqual(Array.from(new TextEncoder().encode('new')))
  })

  it('parses multiple hunks in one patch', () => {
    const patch = '@@ -1,1 +1,1 @@\n-a\n+b\n@@ -10,1 +10,1 @@\n-c\n+d\n'
    const hunks = parseProviderPatch(patch)
    expect(hunks).toHaveLength(2)
    expect(hunks.map(hunk => hunk.oldStart)).toEqual([1, 10])
  })

  it('skips a malformed hunk header instead of throwing', () => {
    const patch = 'not a hunk header\n@@ -1,1 +1,1 @@\n-a\n+b\n'
    expect(() => parseProviderPatch(patch)).not.toThrow()
    const hunks = parseProviderPatch(patch)
    expect(hunks).toHaveLength(1)
    expect(hunks[0]!.oldStart).toBe(1)
  })

  it('skips a hunk header whose counts exceed the maximum representable line number', () => {
    const patch = '@@ -99999999999,1 +1,1 @@\n-a\n+b\n'
    expect(parseProviderPatch(patch)).toEqual([])
  })

  it('never sets a hunk selection for provider-sourced diffs', () => {
    const hunks = parseProviderPatch('@@ -1,1 +1,1 @@\n-a\n+b\n')
    expect(hunks[0]!.selection).toBeNull()
  })
})
