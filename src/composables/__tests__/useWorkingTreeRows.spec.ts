import { describe, expect, it } from 'vitest'

import { workingTreeRows } from '@/composables/useWorkingTreeRows'
import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import type { StatusEntry } from '@/types/generated/bindings'

const entries: readonly StatusEntry[] = [
  { path: 'both.ts', origPath: null, indexStatus: 'added', worktreeStatus: 'modified' },
  { path: 'new.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'untracked' },
  { path: 'renamed.ts', origPath: 'old.ts', indexStatus: 'renamed', worktreeStatus: 'unmodified' },
  { path: 'conflict.ts', origPath: null, indexStatus: 'conflicted', worktreeStatus: 'conflicted' },
  { path: 'ignored.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'ignored' },
]

describe('workingTreeRows', () => {
  it('emits one row per group membership with a unique key', () => {
    expect(entries.length).toBe(5)
    const rows = workingTreeRows(entries)
    expect(rows).toHaveLength(5)
    expect(rows.map((row) => [row.group, row.entry.path])).toEqual([
      ['staged', 'both.ts'],
      ['staged', 'renamed.ts'],
      ['unstaged', 'both.ts'],
      ['unstaged', 'conflict.ts'],
      ['untracked', 'new.ts'],
    ])
    expect(new Set(rows.map((row) => row.key)).size).toBe(rows.length)
    expect(rows.some((row) => row.entry.path === 'ignored.ts')).toBe(false)
  })

  it('reads the status of the side the row belongs to', () => {
    const rows = workingTreeRows(entries)
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.map((row) => row.status)).toEqual(['added', 'renamed', 'modified', 'conflicted', 'untracked'])
    const renamed = rows.filter((row) => row.entry.origPath !== null)
    expect(renamed).toHaveLength(1)
    expect(renamed[0].label).toBe(REPOSITORY_STATUS_COPY.renamedPath('old.ts', 'renamed.ts'))
    const plain = rows.filter((row) => row.entry.origPath === null)
    expect(plain).toHaveLength(4)
    expect(plain.every((row) => row.label === row.entry.path)).toBe(true)
  })

  it('collapses an empty group to no rows while keeping the populated ones', () => {
    expect(REPOSITORY_STATUS_GROUPS).toContain('untracked')
    const tracked = entries.filter((entry) => entry.worktreeStatus !== 'untracked')
    expect(tracked).toHaveLength(4)
    const rows = workingTreeRows(tracked)
    expect(rows).toHaveLength(4)
    expect(rows.filter((row) => row.group === 'untracked')).toHaveLength(0)
    expect(rows.filter((row) => row.group === 'staged')).toHaveLength(2)
    expect(rows.filter((row) => row.group === 'unstaged')).toHaveLength(2)
    expect(workingTreeRows([])).toHaveLength(0)
  })
})
