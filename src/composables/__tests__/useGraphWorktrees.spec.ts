import { describe, expect, it } from 'vitest'

import { collectGraphWorktrees } from '@/composables/useGraphWorktrees'
import type { WorktreeRow } from '@/composables/useWorktrees'
import type { RepositoryStatus, StatusEntry } from '@/types/generated/bindings'

const status: RepositoryStatus = { head: 'main', headSha: 'head', detached: false, entries: [{ path: 'a.rs', origPath: null, indexStatus: 'modified', worktreeStatus: 'modified' }] }
function tree(path: string): WorktreeRow {
  const worktree = { path, branchName: 'main', headOid: 'head', locked: false, lockReason: null, prunable: false }
  return { worktree, state: { worktree, cleanupRecovery: [], isCurrent: false, status }, error: null }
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

  it('eliminates exact remote catalog path duplicate while retaining synthetic endpoint and distinct siblings', () => {
    const endpoint = 'remote://session-1/grant-1'
    const catalogPath = '/home/gitvane/.local/state/phase2-native-worker/leased-worktree'
    const siblingPath = '/home/gitvane/.local/state/phase2-native-worker/sibling-worktree'
    const physicalCurrent = tree(catalogPath)
    const siblingSameHead = tree(siblingPath)

    const rows = collectGraphWorktrees([physicalCurrent, siblingSameHead], endpoint, status, catalogPath)
    expect(rows).toHaveLength(2)
    const synthetic = rows.find((r) => r.path === endpoint)
    expect(synthetic).toMatchObject({ path: endpoint, isCurrent: true, headOid: status.headSha })
    const sibling = rows.find((r) => r.path === siblingPath)
    expect(sibling).toMatchObject({ path: siblingPath, isCurrent: false })
    expect(rows.find((r) => r.path === catalogPath)).toBeUndefined()
  })

  it('preserves same-head and path-suffix siblings and only excludes exact string match', () => {
    const endpoint = 'remote://session-1/grant-1'
    const catalogPath = '/srv/app/worker'
    const suffixSibling = tree('/other/prefix/worker')
    const sameHeadSibling = tree('/srv/app/other-worker')
    const physicalCurrent = tree(catalogPath)

    const rows = collectGraphWorktrees([physicalCurrent, suffixSibling, sameHeadSibling], endpoint, status, catalogPath)
    expect(rows).toHaveLength(3)
    expect(rows.find((r) => r.path === catalogPath)).toBeUndefined()
    expect(rows.find((r) => r.path === suffixSibling.worktree.path)).toBeDefined()
    expect(rows.find((r) => r.path === sameHeadSibling.worktree.path)).toBeDefined()
    expect(rows.find((r) => r.path === endpoint)).toBeDefined()
  })

  it('ignores currentRemoteWorktreePath alias for local repositories', () => {
    const rows = collectGraphWorktrees([tree('/current'), tree('/other')], '/current', status, '/other')
    expect(rows).toHaveLength(2)
    expect(rows.find((r) => r.path === '/current')).toMatchObject({ isCurrent: true })
    expect(rows.find((r) => r.path === '/other')).toMatchObject({ isCurrent: false })
  })

  it('does not guess or exclude when currentRemoteWorktreePath is missing for remote repositories', () => {
    const endpoint = 'remote://session-1/grant-1'
    const physicalRow = tree('/srv/app/leased')
    const withoutArg = collectGraphWorktrees([physicalRow], endpoint, status)
    expect(withoutArg).toHaveLength(2)
    expect(withoutArg.find((r) => r.path === physicalRow.worktree.path)).toBeDefined()
    expect(withoutArg.find((r) => r.path === endpoint)).toBeDefined()

    const withNull = collectGraphWorktrees([physicalRow], endpoint, status, null)
    expect(withNull).toHaveLength(2)
    expect(withNull.find((r) => r.path === physicalRow.worktree.path)).toBeDefined()
    expect(withNull.find((r) => r.path === endpoint)).toBeDefined()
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
