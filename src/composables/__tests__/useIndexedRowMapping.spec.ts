import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { buildIndexedRowMapping } from '@/composables/useIndexedRowMapping'
import type { WorktreeRowGroup } from '@/composables/useIndexedRowMapping'

function worktree(path: string, headOid: string) {
  return { path, headOid, branchName: null, changeCount: 1, isCurrent: false }
}

describe('buildIndexedRowMapping', () => {
  it('keeps the mapping implementation free of explanatory JSDoc', () => {
    const source = readFileSync(new URL('../useIndexedRowMapping.ts', import.meta.url), 'utf8')
    expect(source).not.toMatch(/\/\*\*[\s\S]*?\*\/\s*export function buildIndexedRowMapping/)
  })

  it('inserts three distinct HEADs immediately before their own commit row, in commit order', () => {
    const groups: WorktreeRowGroup[] = [
      { commitPosition: 12, worktrees: [worktree('/c', 'c')] },
      { commitPosition: 0, worktrees: [worktree('/a', 'a')] },
      { commitPosition: 5, worktrees: [worktree('/b', 'b')] },
    ]
    const mapping = buildIndexedRowMapping(groups)
    expect(mapping.extraRows).toBe(3)
    expect(mapping.toDisplayRow(0)).toBe(1)
    expect(mapping.toDisplayRow(5)).toBe(7)
    expect(mapping.toDisplayRow(12)).toBe(15)
    expect(mapping.fromDisplayRow(0)).toEqual({ kind: 'worktree', worktree: worktree('/a', 'a'), group: groups[1] })
    expect(mapping.fromDisplayRow(1)).toEqual({ kind: 'commit', commitIndex: 0 })
    for (let commitIndex = 0; commitIndex <= 12; commitIndex += 1) {
      const row = mapping.toDisplayRow(commitIndex)
      expect(mapping.fromDisplayRow(row)).toEqual({ kind: 'commit', commitIndex })
    }
  })

  it('groups multiple worktrees sharing one HEAD into contiguous rows before that commit', () => {
    const shared = [worktree('/a', 'head'), worktree('/b', 'head'), worktree('/c', 'head')]
    const mapping = buildIndexedRowMapping([{ commitPosition: 5, worktrees: shared }])
    expect(mapping.extraRows).toBe(3)
    expect([0, 1, 2].map(offset => mapping.worktreeRow(0, offset))).toEqual([5, 6, 7])
    expect(mapping.toDisplayRow(5)).toBe(8)
    shared.forEach((tree, offset) => {
      expect(mapping.fromDisplayRow(5 + offset)).toEqual({ kind: 'worktree', worktree: tree, group: mapping.groups[0] })
    })
  })

  it('renders a HEAD at commit index 0 as row 0 without shifting into negative rows', () => {
    const mapping = buildIndexedRowMapping([{ commitPosition: 0, worktrees: [worktree('/a', 'a')] }])
    expect(mapping.worktreeRow(0, 0)).toBe(0)
    expect(mapping.toDisplayRow(0)).toBe(1)
    expect(mapping.fromDisplayRow(0)).toMatchObject({ kind: 'worktree' })
  })

  it('has no extra rows and passes commit indices through unchanged when no HEAD is resolved', () => {
    const mapping = buildIndexedRowMapping([])
    expect(mapping.extraRows).toBe(0)
    expect(mapping.toDisplayRow(0)).toBe(0)
    expect(mapping.toDisplayRow(999_999)).toBe(999_999)
    expect(mapping.fromDisplayRow(999_999)).toEqual({ kind: 'commit', commitIndex: 999_999 })
  })

  it('resolves rows correctly at million-row scale with a small number of sparse groups', () => {
    const groups: WorktreeRowGroup[] = [0, 250_000, 500_000, 999_999].map((commitPosition, index) => ({
      commitPosition, worktrees: [worktree(`/w${index}`, `head-${index}`)],
    }))
    const mapping = buildIndexedRowMapping(groups)
    expect(mapping.extraRows).toBe(4)
    expect(mapping.toDisplayRow(0)).toBe(1)
    expect(mapping.toDisplayRow(249_999)).toBe(250_000)
    expect(mapping.toDisplayRow(250_000)).toBe(250_002)
    expect(mapping.toDisplayRow(999_999)).toBe(1_000_003)
    expect(mapping.fromDisplayRow(1_000_003)).toEqual({ kind: 'commit', commitIndex: 999_999 })
    expect(mapping.fromDisplayRow(500_002)).toMatchObject({ kind: 'worktree' })
  })
})
