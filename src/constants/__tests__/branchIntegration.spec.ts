import { describe, expect, it } from 'vitest'

import { branchIntegrationReason } from '@/constants/branchIntegration'

const PREVIEW_LIMIT = 3

describe('branch integration dirty worktree copy', () => {
  it('names the overlapping repository-relative files and never an absolute path', () => {
    const reason = branchIntegrationReason({ kind: 'dirtyTarget', paths: ['src/lib.rs'] })
    expect(reason).toContain('src/lib.rs')
    expect(reason).not.toContain('/Users')
    expect(reason).toContain('overwritten')
  })

  it('limits the listed files and counts the rest', () => {
    const paths = ['a.txt', 'b.txt', 'c.txt', 'd.txt', 'e.txt']
    expect(paths.length).toBeGreaterThan(PREVIEW_LIMIT)
    const reason = branchIntegrationReason({ kind: 'dirtySource', paths })
    expect(reason).toContain('a.txt, b.txt, c.txt')
    expect(reason).not.toContain('d.txt')
    expect(reason).toContain('and 2 more')
  })

  it('explains an in-progress operation when no file is listed', () => {
    const reason = branchIntegrationReason({ kind: 'dirtyTarget', paths: [] })
    expect(reason).toContain('in progress')
  })

  it('keeps the source and target copy distinct', () => {
    const target = branchIntegrationReason({ kind: 'dirtyTarget', paths: ['x'] })
    const source = branchIntegrationReason({ kind: 'dirtySource', paths: ['x'] })
    expect(target).not.toBe(source)
  })
})
