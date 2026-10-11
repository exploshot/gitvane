import { describe, expect, it } from 'vitest'

import { operationBranchNames } from '@/composables/useStackPanel'
import { stackOperationFixture } from '@/tests/support/stackFixtures'

describe('useStackPanel operation branches', () => {
  it('lists each updated branch once in step order', () => {
    const operation = stackOperationFixture()
    expect(operation.steps.length).toBeGreaterThan(0)
    const repeated = { ...operation, steps: [...operation.steps, ...operation.steps.slice(0, 1)] }
    expect(operationBranchNames(repeated)).toEqual(['feature/b', 'feature/c', 'feature/join'])
  })
})
