import { expect, it } from 'vitest'

import { CONFLICT_ALIGNMENT_CELL_BUDGET } from '@/constants/conflict'
import { alignEqualWithBudget } from '@/utils/conflictAlignment'

it('caps a divergent 10,000-line alignment and keeps equal boundaries', () => {
  const lineCount = 10_000
  const left = ['start', ...Array.from({ length: lineCount }, (_, index) => `ours-${index}`), 'end']
  const right = ['start', ...Array.from({ length: lineCount }, (_, index) => `theirs-${index}`), 'end']
  expect(lineCount * lineCount).toBeGreaterThan(CONFLICT_ALIGNMENT_CELL_BUDGET)
  expect(alignEqualWithBudget(left, right)).toEqual({
    complete: false,
    pairs: [{ left: 0, right: 0 }, { left: lineCount + 1, right: lineCount + 1 }],
  })
})
