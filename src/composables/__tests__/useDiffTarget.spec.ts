import { describe, expect, it } from 'vitest'

import { diffTargetKey, sameDiffTarget } from '@/composables/useDiffTarget'

describe('sameDiffTarget', () => {
  it('distinguishes tree-to-workdir targets by their tree SHA', () => {
    const target = { kind: 'treeToWorkdir', sha: 'tree-sha' } as const
    const sameTarget = { kind: 'treeToWorkdir', sha: 'tree-sha' } as const
    const differentTarget = { kind: 'treeToWorkdir', sha: 'other-tree-sha' } as const

    expect(sameDiffTarget(target, sameTarget)).toBe(true)
    expect(sameDiffTarget(target, differentTarget)).toBe(false)
    expect(diffTargetKey(target)).not.toBe(diffTargetKey(differentTarget))
  })
})
