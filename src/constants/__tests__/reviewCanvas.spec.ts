import { describe, expect, it } from 'vitest'

import {
  REVIEW_CANVAS_ZOOM_MAX,
  REVIEW_CANVAS_ZOOM_MIN,
  reviewCanvasCardHeight,
  reviewCanvasFileHeight,
} from '@/constants/reviewCanvas'
import { REVIEW_DENSITY_OPTIONS } from '@/constants/reviewAnalysis'
import { REVIEW_SHORTCUTS } from '@/constants/reviewShortcuts'
import type { ReviewDensity } from '@/types/generated/bindings'

const REVIEW_DENSITY_VALUES: readonly ReviewDensity[] = ['0.1x', '1x', '10x']

const MINIMUM_SHORTCUT_POPULATION = 12

describe('REVIEW_DENSITY_OPTIONS', () => {
  it('labels every ReviewDensity value exactly once and never with a bare multiplier', () => {
    expect(REVIEW_DENSITY_OPTIONS.length).toBe(3)
    expect(new Set(REVIEW_DENSITY_OPTIONS.map((option) => option.value)))
      .toEqual(new Set(REVIEW_DENSITY_VALUES))
    for (const option of REVIEW_DENSITY_OPTIONS) expect(option.label).not.toMatch(/^\d/)
  })
})

describe('REVIEW_SHORTCUTS', () => {
  it('binds every shortcut key to exactly one action', () => {
    expect(REVIEW_SHORTCUTS.length).toBeGreaterThanOrEqual(MINIMUM_SHORTCUT_POPULATION)
    const keys = REVIEW_SHORTCUTS.flatMap((shortcut) => shortcut.keys)
    expect(new Set(keys).size).toBe(keys.length)
  })
})

describe('REVIEW_CANVAS zoom bounds', () => {
  it('keeps zoom bounds ordered around 1', () => {
    expect(REVIEW_CANVAS_ZOOM_MIN).toBeLessThan(1)
    expect(REVIEW_CANVAS_ZOOM_MAX).toBeGreaterThan(1)
    expect(REVIEW_CANVAS_ZOOM_MIN).toBeLessThan(REVIEW_CANVAS_ZOOM_MAX)
  })
})

describe('reviewCanvasCardHeight', () => {
  it('allocates more height to wrapped titles and explanations at readable densities', () => {
    const short = { title: 'Short title', explanation: 'Short explanation' }
    const long = { title: 'A long section summary that wraps across the available card width',
      explanation: 'A detailed explanation that also needs another line inside the review card' }
    const densities: ReviewDensity[] = ['1x', '10x']
    expect(densities.length).toBeGreaterThan(0)
    for (const density of densities) expect(reviewCanvasCardHeight(long, density)).toBeGreaterThan(reviewCanvasCardHeight(short, density))
  })
  it('allocates more height to wrapped file explanations', () => {
    expect(reviewCanvasFileHeight({ explanation: 'A long explanation that wraps across the file card width' }))
      .toBeGreaterThan(reviewCanvasFileHeight({ explanation: 'Short' }))
  })
})
