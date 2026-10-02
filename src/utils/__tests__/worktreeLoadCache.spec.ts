import { describe, expect, it } from 'vitest'

import { retainOpenWorktreeTabs } from '@/utils/worktreeLoadCache'

describe('worktree load cache', () => {
  it('removes cache entries for closed tabs', () => {
    const loadedGeneration = new Map([
      ['tab-open', 1],
      ['tab-closed', 2],
    ])
    const initialEntries = [...loadedGeneration.keys()]
    expect(initialEntries.length).toBeGreaterThan(1)

    retainOpenWorktreeTabs(loadedGeneration, ['tab-open'])

    const retainedEntries = [...loadedGeneration.keys()]
    expect(retainedEntries.length).toBeGreaterThan(0)
    expect(retainedEntries).toEqual(['tab-open'])
  })
})
