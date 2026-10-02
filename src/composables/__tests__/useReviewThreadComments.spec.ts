import { describe, expect, it } from 'vitest'

import { toReviewThreadComment } from '@/composables/useReviewThreadComments'
import type { ProviderReviewComment } from '@/types/generated/bindings'

function comment(overrides: Partial<ProviderReviewComment> = {}): ProviderReviewComment {
  return {
    id: 'c1', author: 'reviewer', body: 'Please clarify', createdAt: '2024-01-01T00:00:00Z',
    path: 'src/a.ts', line: 3, headOid: 'b'.repeat(40), threadId: null, resolved: false,
    ...overrides,
  }
}

describe('toReviewThreadComment createdAtSeconds', () => {
  it('maps a valid ISO createdAt to its finite epoch-seconds value', () => {
    const result = toReviewThreadComment(comment({ createdAt: '2024-01-01T00:00:00Z' }))
    expect(result.createdAtSeconds).toBe(1704067200)
  })

  it('maps an unparseable provider createdAt to null instead of NaN', () => {
    expect(toReviewThreadComment(comment({ createdAt: '' })).createdAtSeconds).toBeNull()
    expect(toReviewThreadComment(comment({ createdAt: 'not-a-date' })).createdAtSeconds).toBeNull()
  })

  it('never claims a submitted provider comment is pending', () => {
    expect('pending' in toReviewThreadComment(comment())).toBe(false)
  })
})
