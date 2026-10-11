import { describe, expect, it } from 'vitest'

import {
  REVIEW_CHANGE_KIND_GROUPS,
  REVIEW_CHANGE_KIND_LABELS,
  REVIEW_KIND_TONES,
  REVIEW_PRIORITY_LABELS,
  REVIEW_PRIORITY_TONES,
} from '@/constants/reviewAnalysis'

describe('review status pill presentation', () => {
  it('maps code, support and noise kinds to the shared tones', () => {
    expect(REVIEW_CHANGE_KIND_LABELS.runtime).toBe('Runtime')
    expect(REVIEW_KIND_TONES[REVIEW_CHANGE_KIND_GROUPS.runtime]).toBe('accent')
    expect(REVIEW_KIND_TONES[REVIEW_CHANGE_KIND_GROUPS.test]).toBe('info')
    expect(REVIEW_KIND_TONES[REVIEW_CHANGE_KIND_GROUPS.snapshot]).toBe('neutral')
  })

  it('maps review priority labels to the shared tones', () => {
    expect(REVIEW_PRIORITY_LABELS.primary).toBe('Primary')
    expect(REVIEW_PRIORITY_TONES.primary).toBe('accent')
    expect(REVIEW_PRIORITY_TONES.secondary).toBe('info')
    expect(REVIEW_PRIORITY_TONES.skim).toBe('neutral')
  })
})
