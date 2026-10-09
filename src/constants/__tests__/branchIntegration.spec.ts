import { describe, expect, it } from 'vitest'

import { branchIntegrationReason } from '@/constants/branchIntegration'

const PREVIEW_LIMIT = 3

describe('branch integration dirty worktree copy', () => {
  it('names the overlapping repository-relative files and never an absolute path', () => {
    const reason = branchIntegrationReason({ kind: 'dirtyTarget', paths: ['src/lib.rs'], omitted: 0 })
    expect(reason).toContain('src/lib.rs')
    expect(reason).not.toContain('/Users')
    expect(reason).toContain('overwritten')
  })

  it('limits the listed files and counts the rest', () => {
    const paths = ['a.txt', 'b.txt', 'c.txt', 'd.txt', 'e.txt']
    expect(paths.length).toBeGreaterThan(PREVIEW_LIMIT)
    const reason = branchIntegrationReason({ kind: 'dirtySource', paths, omitted: 0 })
    expect(reason).toContain('a.txt, b.txt, c.txt')
    expect(reason).not.toContain('d.txt')
    expect(reason).toContain('and 2 more')
  })

  it('includes paths omitted by the bounded backend payload', () => {
    const reason = branchIntegrationReason({ kind: 'dirtySource', paths: ['a.txt', 'b.txt', 'c.txt'], omitted: 8 })
    expect(reason).toContain('and 8 more')
  })

  it('explains an in-progress operation when no file is listed', () => {
    const reason = branchIntegrationReason({ kind: 'dirtyTarget', paths: [], omitted: 0 })
    expect(reason).toContain('in progress')
  })

  it('keeps the source and target copy distinct', () => {
    const target = branchIntegrationReason({ kind: 'dirtyTarget', paths: ['x'], omitted: 0 })
    const source = branchIntegrationReason({ kind: 'dirtySource', paths: ['x'], omitted: 0 })
    expect(target).not.toBe(source)
  })
})
