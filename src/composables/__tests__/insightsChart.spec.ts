import { describe, expect, it } from 'vitest'

import { barGeometry, calendarCellSize, divergingY, niceAxis, presetRange, punchOpacity, punchRadius, tooltipPercent } from '@/composables/insightsChart'
import {
  INSIGHTS_CALENDAR_GAP, INSIGHTS_CALENDAR_LABEL_WIDTH, INSIGHTS_CALENDAR_MIN_CELL,
  INSIGHTS_CALENDAR_MAX_CELL, INSIGHTS_CHART_BAR_MAX_WIDTH, INSIGHTS_DATE_PRESETS,
  INSIGHTS_DEFAULT_DAYS, INSIGHTS_PUNCH_MAX_RADIUS, INSIGHTS_PUNCH_MIN_RADIUS,
  INSIGHTS_CHART_TOP, INSIGHTS_CHART_BOTTOM,
  INSIGHTS_WEEKDAYS,
} from '@/constants/repositoryInsights'

describe('repository insights chart math', () => {
  it('chooses readable integer ticks around actual peaks', () => {
    expect(niceAxis(7)).toEqual({ maximum: 8, ticks: [0, 2, 4, 6, 8] })
    expect(niceAxis(1)).toEqual({ maximum: 1, ticks: [0, 1] })
    expect(niceAxis(981)).toEqual({ maximum: 1000, ticks: [0, 250, 500, 750, 1000] })
    expect(niceAxis(0).ticks).toEqual([0, 1, 2, 3, 4])
  })

  it('preserves the full-year calendar width', () => {
    const width = 1200
    const columns = 53
    const cell = calendarCellSize(width, columns)
    expect(INSIGHTS_CALENDAR_LABEL_WIDTH + INSIGHTS_CALENDAR_GAP + columns * cell
      + (columns - 1) * INSIGHTS_CALENDAR_GAP).toBeCloseTo(width)
  })

  it('clamps short-range cells to readable square tokens', () => {
    const width = 1200
    expect(INSIGHTS_CALENDAR_MAX_CELL).toBe(20)
    for (const days of INSIGHTS_DATE_PRESETS.slice(0, 2)) {
      const columns = Math.ceil((days + INSIGHTS_WEEKDAYS.length - 1) / INSIGHTS_WEEKDAYS.length)
      expect(calendarCellSize(width, columns)).toBe(INSIGHTS_CALENDAR_MAX_CELL)
    }
    expect(calendarCellSize(width, 26)).toBe(INSIGHTS_CALENDAR_MAX_CELL)
    expect(calendarCellSize(40, Math.ceil(INSIGHTS_DEFAULT_DAYS / INSIGHTS_WEEKDAYS.length)))
      .toBe(INSIGHTS_CALENDAR_MIN_CELL)
    expect(calendarCellSize(40, Math.ceil(INSIGHTS_DATE_PRESETS[0] / INSIGHTS_WEEKDAYS.length)))
      .toBe(INSIGHTS_CALENDAR_MIN_CELL)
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
    expect(first.width).toBe(INSIGHTS_CHART_BAR_MAX_WIDTH)
    expect(last.x).toBeGreaterThan(first.x)
    expect(barGeometry(0, 4, 400, 0, 2).width).toBe(INSIGHTS_CHART_BAR_MAX_WIDTH / 2)
    expect(barGeometry(0, 1200, 900, 0, 1).width).toBeGreaterThan(0)
    expect(tooltipPercent(0, 365, 300)).toBe(40)
  })

  it('places additions and deletions on opposite sides of one zero line', () => {
    const middle = (INSIGHTS_CHART_TOP + INSIGHTS_CHART_BOTTOM) / 2
    expect(divergingY(0, 100)).toBe(middle)
    expect(divergingY(100, 100)).toBe(INSIGHTS_CHART_TOP)
    expect(divergingY(-100, 100)).toBe(INSIGHTS_CHART_BOTTOM)
  })

  it('selects each preset with an inclusive through date', () => {
    expect(presetRange(30, 1000, 1)).toEqual({ from: 971, through: 1000 })
    expect(presetRange(90, 1000, 1)).toEqual({ from: 911, through: 1000 })
    expect(presetRange(365, 1000, 1)).toEqual({ from: 636, through: 1000 })
    expect(presetRange(0, 1000, 1)).toEqual({ from: 1, through: 1000 })
  })
})
