import { describe, expect, it } from 'vitest'
import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { splitDiffLines } from '@/composables/useSplitDiff'

describe('split diff alignment', () => {
  it('pairs replacements and preserves context and escaped source text', () => {
    expect(mixedHunk.lines.length).toBeGreaterThan(0)
    const rows = splitDiffLines(mixedHunk.lines)
    expect(rows).toHaveLength(3)
    expect(rows[1].old?.origin).toBe('deletion')
    expect(rows[1].next?.content).toContain('<script>')
    expect(rows[0].old).toEqual(rows[0].next)
    expect(rows[2].old).toEqual(rows[2].next)
  })
})
