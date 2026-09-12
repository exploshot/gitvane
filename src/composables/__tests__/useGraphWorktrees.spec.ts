import { describe, expect, it } from 'vitest'

import { collectGraphWorktrees } from '@/composables/useGraphWorktrees'
import type { WorktreeRow } from '@/composables/useWorktrees'
import type { RepositoryStatus, StatusEntry } from '@/types/generated/bindings'

const status: RepositoryStatus = { head: 'main', headSha: 'head', detached: false, entries: [{ path: 'a.rs', origPath: null, indexStatus: 'modified', worktreeStatus: 'modified' }] }
function tree(path: string): WorktreeRow {
  const worktree = { path, branchName: 'main', headOid: 'head', locked: false, prunable: false }
  return { worktree, state: { worktree, isCurrent: false, status }, error: null }
}

describe('collectGraphWorktrees', () => {
  it('uses current repository status in preference to its older worktree snapshot', () => {
    const rows = collectGraphWorktrees([tree('/current'), tree('/other')], '/current', { ...status, entries: [...status.entries, { ...status.entries[0]!, path: 'b.rs' }] })
    expect(rows).toHaveLength(2)
    expect(rows.find((row) => row.path === '/current')).toMatchObject({ changeCount: 2, isCurrent: true })
    expect(rows.find((row) => row.path === '/other')).toMatchObject({ changeCount: 1, isCurrent: false })
  })

  it('counts a staged and unstaged change to one file once', () => {
    const rows = collectGraphWorktrees([], '/current', status)
    expect(rows).toHaveLength(1)
    expect(rows[0]!.changeCount).toBe(1)
  })

  it('retains clean worktree metadata but does not invent status for errored or malformed snapshots', () => {
    const failed = { ...tree('/failed'), error: { code: 'worktree' as const, message: 'Unavailable' } }
    const clean = collectGraphWorktrees([failed], '/clean', { ...status, entries: [] })
    expect(clean).toHaveLength(1)
    expect(clean[0]!.changeCount).toBe(0)
    expect(collectGraphWorktrees([], '/unborn', { ...status, headSha: null })).toEqual([])
    expect(collectGraphWorktrees([], '/invalid', { ...status, entries: [null] as unknown as StatusEntry[] })).toEqual([])
  })

  it('ignores mismatched worktree snapshots instead of attributing changes to a different path', () => {
    const row = tree('/first')
    row.state = { ...row.state!, worktree: { ...row.worktree, path: '/second' } }
    expect(collectGraphWorktrees([row], null, null)).toEqual([])
  })
})

it('aggregates staged/untracked/deleted/conflicted paths once, with conflicts taking precedence', () => {
  const entries: StatusEntry[] = [
    { path: 'modified', origPath: null, indexStatus: 'modified', worktreeStatus: 'modified' },
    { path: 'added', origPath: null, indexStatus: 'added', worktreeStatus: 'modified' },
    { path: 'deleted', origPath: null, indexStatus: 'modified', worktreeStatus: 'deleted' },
    { path: 'conflict', origPath: null, indexStatus: 'deleted', worktreeStatus: 'conflicted' },
    { path: 'untracked', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'untracked' },
  ]
  const rows = collectGraphWorktrees([], '/current', { ...status, entries })
  expect(rows).toHaveLength(1)
  expect(rows[0]).toMatchObject({ changeCount: entries.length, counts: { modified: 1, added: 2, deleted: 1, conflicted: 1 } })
})
