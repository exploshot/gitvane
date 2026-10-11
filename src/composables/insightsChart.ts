import { onBeforeUnmount, ref, watch, type Ref } from 'vue'

import {
  INSIGHTS_AXIS_TICKS, INSIGHTS_CALENDAR_GAP, INSIGHTS_CALENDAR_LABEL_WIDTH,
  INSIGHTS_CALENDAR_MIN_CELL, INSIGHTS_CALENDAR_MAX_CELL, INSIGHTS_DEFAULT_DAYS,
  INSIGHTS_WEEKDAYS, INSIGHTS_CHART_BAR_GAP, INSIGHTS_CHART_BAR_GAP_DIVISOR,
  INSIGHTS_CHART_BAR_MAX_WIDTH, INSIGHTS_CHART_MIN_WIDTH,
  INSIGHTS_CHART_TOP, INSIGHTS_CHART_BOTTOM, INSIGHTS_NICE_STEPS, INSIGHTS_PERCENT,
  INSIGHTS_TICK_PRECISION, INSIGHTS_TOOLTIP_MAX_WIDTH,
  INSIGHTS_PUNCH_MAX_RADIUS, INSIGHTS_PUNCH_MIN_RADIUS, INSIGHTS_TOOLTIP_EDGE_PERCENT,
} from '@/constants/repositoryInsights'

export function useInsightsWidth(element: Ref<HTMLElement | null>): Ref<number> {
  const width = ref(INSIGHTS_CHART_MIN_WIDTH)
  let observer: ResizeObserver | null = null
  watch(element, target => {
    observer?.disconnect()
    if (target === null) return
    width.value = Math.max(INSIGHTS_CHART_MIN_WIDTH, target.getBoundingClientRect().width)
    if (typeof ResizeObserver !== 'function') return
    observer = new ResizeObserver(entries => {
      const measurement = entries[0]?.contentRect.width
      if (measurement !== undefined && measurement > 0) width.value = measurement
    })
    observer.observe(target)
  }, { flush: 'post' })
  onBeforeUnmount(() => observer?.disconnect())
  return width
}

export function calendarCellSize(width: number, columns: number): number {
  if (columns <= 0) return 0
  const available = Math.max(0, width - INSIGHTS_CALENDAR_LABEL_WIDTH - INSIGHTS_CALENDAR_GAP)
  const fitted = (available - INSIGHTS_CALENDAR_GAP * (columns - 1)) / columns
  if (columns >= Math.ceil(INSIGHTS_DEFAULT_DAYS / INSIGHTS_WEEKDAYS.length))
    return Math.max(INSIGHTS_CALENDAR_MIN_CELL, fitted)
  return Math.max(INSIGHTS_CALENDAR_MIN_CELL, Math.min(INSIGHTS_CALENDAR_MAX_CELL, fitted))
}

export function punchRadius(count: number, peak: number): number {
  if (count <= 0 || peak <= 0) return 0
  return INSIGHTS_PUNCH_MIN_RADIUS
    + Math.sqrt(Math.min(count, peak) / peak) * (INSIGHTS_PUNCH_MAX_RADIUS - INSIGHTS_PUNCH_MIN_RADIUS)
}

export function punchOpacity(count: number, peak: number): number {
  if (count <= 0 || peak <= 0) return 0
  return Math.sqrt(Math.min(count, peak) / peak)
}

export function presetRange(days: number, today: number, earliest: number): { from: number; through: number } {
  return { from: days === 0 ? earliest : today - days + 1, through: today }
}

export function niceAxis(peak: number): { maximum: number; ticks: number[] } {
  if (peak <= 0) return { maximum: INSIGHTS_AXIS_TICKS, ticks: Array.from({ length: INSIGHTS_AXIS_TICKS + 1 }, (_, index) => index) }
  if (peak <= INSIGHTS_AXIS_TICKS) return { maximum: peak, ticks: Array.from({ length: peak + 1 }, (_, index) => index) }
  const rough = peak / INSIGHTS_AXIS_TICKS
  const magnitude = 10 ** Math.floor(Math.log10(rough))
  const normalized = rough / magnitude
  const factor = INSIGHTS_NICE_STEPS.find(candidate => candidate >= normalized) ?? INSIGHTS_NICE_STEPS.at(-1)!
  const step = factor * magnitude
  const maximum = Math.ceil(peak / step) * step
  const count = Math.round(maximum / step)
  return { maximum, ticks: Array.from({ length: count + 1 }, (_, index) => Math.round(index * step * INSIGHTS_TICK_PRECISION) / INSIGHTS_TICK_PRECISION) }
}

export function barGeometry(index: number, count: number, width: number, series: number, seriesCount: number): { x: number; width: number } {
  const bucket = width / count
  const inner = Math.max(0, bucket - Math.min(INSIGHTS_CHART_BAR_GAP, bucket / INSIGHTS_CHART_BAR_GAP_DIVISOR))
  const groupWidth = Math.min(INSIGHTS_CHART_BAR_MAX_WIDTH, inner)
  const barWidth = groupWidth / seriesCount
  return { x: index * bucket + (bucket - groupWidth) / 2 + series * barWidth, width: barWidth }
}

export function chartY(value: number, maximum: number): number {
    return INSIGHTS_CHART_BOTTOM - value / maximum * (INSIGHTS_CHART_BOTTOM - INSIGHTS_CHART_TOP)
}

export function divergingY(value: number, maximum: number): number {
  const middle = (INSIGHTS_CHART_TOP + INSIGHTS_CHART_BOTTOM) / 2
  return middle - value / maximum * (INSIGHTS_CHART_BOTTOM - INSIGHTS_CHART_TOP) / 2
}

export function tooltipPercent(index: number, count: number, width: number): number {
  const center = (index + 0.5) / count * INSIGHTS_PERCENT
  const edge = Math.min(INSIGHTS_PERCENT / 2,
    Math.max(INSIGHTS_TOOLTIP_EDGE_PERCENT, INSIGHTS_TOOLTIP_MAX_WIDTH / 2 / width * INSIGHTS_PERCENT))
  return Math.max(edge, Math.min(INSIGHTS_PERCENT - edge, center))
}
