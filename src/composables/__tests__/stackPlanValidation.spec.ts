import { describe, expect, it } from 'vitest'
import { isStack, isStackImportPreview } from '@/composables/stackPlanValidation'
import { diamondStackFixture, graphiteImportPreviewFixture } from '@/tests/support/stackFixtures'

describe('stack plan validation', () => {
  it('accepts fixture payloads and rejects malformed nested data', () => {
    const stack = diamondStackFixture()
    const preview = graphiteImportPreviewFixture()
    expect(stack.nodes.length).toBeGreaterThan(0)
    expect(isStack(stack)).toBe(true)
    expect(isStack({ ...stack, nodes: [{ branchName: 1 }] })).toBe(false)
    expect(isStackImportPreview(preview)).toBe(true)
    expect(isStackImportPreview({ ...preview, snapshot: { ...preview.snapshot, digest: 1 } })).toBe(false)
  })
})
