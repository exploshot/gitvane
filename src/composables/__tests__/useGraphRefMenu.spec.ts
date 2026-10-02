import { describe, expect, it } from 'vitest'
import { graphRefEntries, graphRefIdentity, graphRefMenuPlacement, resolveGraphRefEntry } from '@/composables/useGraphRefMenu'
import { GRAPH_REF_MENU_GEOMETRY } from '@/constants/graphRefMenu'
import { childCommit, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'

const current = { ...makeBranch('current', childCommit.sha), isHead: true }
const occupied = makeBranch('occupied', childCommit.sha)
const available = makeBranch('available', childCommit.sha)
const tag = makeBranch('v1', childCommit.sha, 'tag')
const trees = [{ path: '/repo', branchName: 'current' }, { path: '/linked', branchName: 'occupied' }]

describe('graph ref metadata and positioning', () => {
  it('distinguishes current, occupied and available branches sharing one commit', () => {
    const entries = graphRefEntries([current, occupied, available, tag, makeBranch('elsewhere', rootCommit.sha)], childCommit.sha, trees, '/repo')
    expect(entries).toHaveLength(4)
    expect(entries.map(entry => [entry.name, entry.isCurrent, entry.worktreePath, entry.action])).toEqual([
      ['current', true, '/repo', 'none'], ['occupied', false, '/linked', 'openWorktree'],
      ['available', false, null, 'switch'], ['v1', false, null, 'none'],
    ])
  })

  it('marks the current worktree when its canonical path differs from the opened path', () => {
    const [entry] = graphRefEntries([current], childCommit.sha, [{ path: '/private/var/repo', branchName: 'current' }], '/var/repo')
    expect(entry).toMatchObject({ isCurrent: true, worktreePath: '/private/var/repo', action: 'none' })
  })

  it('rejects a moved ref and a worktree path that changed after the menu opened', () => {
    const request = { repositoryKey: '/repo', contextKey: 'scope', sha: childCommit.sha, fullName: occupied.fullName, worktreePath: '/linked' }
    expect(resolveGraphRefEntry(request, [occupied], trees)?.action).toBe('openWorktree')
    expect(resolveGraphRefEntry(request, [{ ...occupied, targetSha: rootCommit.sha }], trees)).toBeNull()
    expect(resolveGraphRefEntry(request, [occupied], [{ path: '/replacement', branchName: 'occupied' }])).toBeNull()
  })

  it('keeps equivalent refreshes stable but changes identity with current ref metadata', () => {
    const identity = graphRefIdentity('/repo', childCommit.sha, [current, available])
    expect(graphRefIdentity('/repo', childCommit.sha, [{ ...current }, { ...available }])).toBe(identity)
    expect(graphRefIdentity('/other', childCommit.sha, [current, available])).not.toBe(identity)
    expect(graphRefIdentity('/repo', childCommit.sha, [current, { ...available, isHead: true }])).not.toBe(identity)
  })

  it('flips and clamps a large menu near the bottom right without changing its row population', () => {
    const viewport = { width: 1280, height: 800 }
    const placement = graphRefMenuPlacement({ left: 1240, top: 750, bottom: 774, width: 25 }, viewport, 2000)
    expect(placement.flipped).toBe(true)
    expect(placement.left + placement.width).toBeLessThanOrEqual(viewport.width - GRAPH_REF_MENU_GEOMETRY.margin)
    expect(placement.top).toBeGreaterThanOrEqual(GRAPH_REF_MENU_GEOMETRY.margin)
    expect(placement.top + placement.maxHeight).toBeLessThanOrEqual(750)
    expect(placement.maxHeight).toBeLessThanOrEqual(GRAPH_REF_MENU_GEOMETRY.maximumHeight)
  })
})

