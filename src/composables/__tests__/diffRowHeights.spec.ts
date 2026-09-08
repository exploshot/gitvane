import { describe, expect, it } from 'vitest'

import { DiffRowHeights } from '@/composables/diffRowHeights'
import { DIFF_VIEWPORT } from '@/constants/diffViewport'

describe('DiffRowHeights', () => {
  it('locates every measured row using cumulative heights without overlapping the following row', () => {
    const heights = [48, 24, 120, 72, 24]
    const index = new DiffRowHeights(heights.length, DIFF_VIEWPORT.rowHeight)
    expect(heights.length).toBeGreaterThan(0)
    heights.forEach((height, position) => index.measure(position, height))
    let top = 0
    heights.forEach((height, position) => {
      expect(index.offset(position)).toBe(top)
      expect(index.indexAt(top)).toBe(position)
      expect(index.indexAt(top + height - 1)).toBe(position)
      top += height
    })
    expect(index.offset(heights.length)).toBe(top)
  })

  it('updates a wrapped header and row when their heights shrink', () => {
    const index = new DiffRowHeights(8, DIFF_VIEWPORT.rowHeight)
    expect(index.measure(0, 96, DIFF_VIEWPORT.headerRows)).toBe(true)
    expect(index.offset(DIFF_VIEWPORT.headerRows)).toBe(96)
    expect(index.measure(DIFF_VIEWPORT.headerRows, 120)).toBe(true)
    expect(index.offset(DIFF_VIEWPORT.headerRows + 1)).toBe(216)
    expect(index.measure(DIFF_VIEWPORT.headerRows, 48)).toBe(true)
    expect(index.offset(DIFF_VIEWPORT.headerRows + 1)).toBe(144)
    expect(index.measure(DIFF_VIEWPORT.headerRows, 48)).toBe(false)
    expect(index.measure(DIFF_VIEWPORT.headerRows, 0)).toBe(false)
  })

  it('reaches the final row with sparse measurements in a hundred thousand line file', () => {
    const count = 100_000
    const index = new DiffRowHeights(count, DIFF_VIEWPORT.rowHeight)
    const measured = [1, 50_000, count - 1]
    expect(measured.length).toBeGreaterThan(0)
    for (const position of measured) expect(index.measure(position, DIFF_VIEWPORT.rowHeight * 3)).toBe(true)
    const end = count * DIFF_VIEWPORT.rowHeight + measured.length * DIFF_VIEWPORT.rowHeight * 2
    expect(index.offset(count)).toBe(end)
    expect(index.indexAt(end - 1)).toBe(count - 1)
    expect(index.indexAt(end)).toBe(count - 1)
  })
})
