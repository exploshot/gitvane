import { describe, expect, it } from 'vitest'

import { REVIEW_ANALYSIS_COPY, reviewProgressLabel } from '@/constants/reviewAnalysis'
import type { ReviewRepositoryProgress } from '@/types/generated/bindings'

describe('review analysis publication progress', () => {
  it('names finalization after every stack is persisted', () => {
    const progress: ReviewRepositoryProgress = {
      phase: 'analyzing', stage: 'saving', filesDone: 2448, filesTotal: 2448,
      stacksDone: 520, stacksTotal: 521, stacksPersisted: 520,
    }
    expect(reviewProgressLabel(progress.phase, progress, true)).toBe(REVIEW_ANALYSIS_COPY.progressPublishing)
    const finalizing = { ...progress, stacksDone: 521, stacksPersisted: 521 }
    expect(reviewProgressLabel(finalizing.phase, finalizing, true)).toBe(REVIEW_ANALYSIS_COPY.progressFinalizing)
  })
})
