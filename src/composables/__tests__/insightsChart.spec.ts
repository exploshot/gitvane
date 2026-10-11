import { describe, expect, it } from 'vitest'

import { barGeometry, calendarCellSize, niceAxis, presetRange, punchOpacity, punchRadius, tooltipPercent } from '@/composables/insightsChart'
import {
  INSIGHTS_CALENDAR_GAP, INSIGHTS_CALENDAR_LABEL_WIDTH, INSIGHTS_PUNCH_MAX_RADIUS,
  INSIGHTS_PUNCH_MIN_RADIUS,
} from '@/constants/repositoryInsights'

describe('repository insights chart math', () => {
  it('chooses readable integer ticks around actual peaks', () => {
    expect(niceAxis(7)).toEqual({ maximum: 8, ticks: [0, 2, 4, 6, 8] })
    expect(niceAxis(1)).toEqual({ maximum: 1, ticks: [0, 1] })
    expect(niceAxis(981)).toEqual({ maximum: 1000, ticks: [0, 250, 500, 750, 1000] })
    expect(niceAxis(0).ticks).toEqual([0, 1, 2, 3, 4])
  })

  it('fits every calendar week into the observed width', () => {
    const width = 1200
    const columns = 53
    const cell = calendarCellSize(width, columns)
    expect(INSIGHTS_CALENDAR_LABEL_WIDTH + INSIGHTS_CALENDAR_GAP + columns * cell
      + (columns - 1) * INSIGHTS_CALENDAR_GAP).toBeCloseTo(width)
    expect(calendarCellSize(40, columns)).toBe(0)
  })

  it('scales dot radius and opacity with counts', () => {
    expect(punchRadius(0, 100)).toBe(0)
    expect(punchRadius(1, 100)).toBeGreaterThan(INSIGHTS_PUNCH_MIN_RADIUS)
    expect(punchRadius(25, 100)).toBeGreaterThan(punchRadius(1, 100))
    expect(punchRadius(100, 100)).toBe(INSIGHTS_PUNCH_MAX_RADIUS)
    expect(punchOpacity(0, 100)).toBe(0)
    expect(punchOpacity(25, 100)).toBeLessThan(punchOpacity(100, 100))
  })

  it('spreads bars across each observed width', () => {
    const first = barGeometry(0, 4, 400, 0, 1)
    const last = barGeometry(3, 4, 400, 0, 1)
    expect(first.x).toBeGreaterThanOrEqual(0)
    expect(last.x + last.width).toBeLessThanOrEqual(400)
    expect(last.x + last.width).toBeGreaterThan(390)
    expect(barGeometry(0, 1200, 900, 0, 1).width).toBeGreaterThan(0)
    expect(tooltipPercent(0, 365, 300)).toBe(40)
  })

  it('selects each preset with an inclusive through date', () => {
    expect(presetRange(30, 1000, 1)).toEqual({ from: 971, through: 1000 })
    expect(presetRange(90, 1000, 1)).toEqual({ from: 911, through: 1000 })
    expect(presetRange(365, 1000, 1)).toEqual({ from: 636, through: 1000 })
    expect(presetRange(0, 1000, 1)).toEqual({ from: 1, through: 1000 })
  })
})
