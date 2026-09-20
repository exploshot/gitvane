import { describe, expect, it } from 'vitest'

import { reviewSectionDiffstat } from '@/composables/useReviewSectionStats'
import { reviewSection } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewSection } from '@/types/generated/bindings'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)

function range(side: 'old' | 'new', lineStart: number, lineEnd: number) {
  return { filePath: 'src/request.ts', side, lineStart, lineEnd, baseOid, headOid, contextHash: digest, targetHash: digest }
}

function section(changedLineRanges: ReviewSection['changedLineRanges']): ReviewSection {
  return reviewSection({
    id: 'handler',
    title: 'Handler',
    reviewPriority: 'primary',
    changeKind: 'runtime',
    explanation: 'Inspect the handler.',
    changedLineRanges,
  })
}

describe('reviewSectionDiffstat', () => {
  it('counts added and removed lines inclusively by side', () => {
    const stat = reviewSectionDiffstat(section([
      range('new', 10, 12),
      range('new', 20, 20),
      range('old', 4, 5),
    ]))

    expect(stat).toEqual({ added: 4, removed: 2 })
  })

  it('returns zero counts for a section with no changed ranges', () => {
    expect(reviewSectionDiffstat(section([]))).toEqual({ added: 0, removed: 0 })
  })
})
