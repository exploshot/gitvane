import { NUMERIC_SETTING_COPY, NUMERIC_SETTING_GROUPING_LOCALE, NUMERIC_SETTING_UNITS } from '@/constants/settings'

export type NumericSettingUnit = 'count' | 'cores' | 'bytes' | 'seconds' | 'milliseconds'

const KIB = 1024
const MIB = KIB * KIB
const GIB = MIB * KIB
const SECONDS_PER_MINUTE = 60
const DECIMAL_VALUE = /^(?:\d+)(?:\.\d+)?$/

export function numericDisplay(value: number, unit: NumericSettingUnit): { value: string; suffix: string; multiplier: number } {
  if (unit === 'bytes') {
    if (value >= GIB && value % GIB === 0) return { value: String(value / GIB), suffix: NUMERIC_SETTING_UNITS.gibibytes, multiplier: GIB }
    if (value >= MIB) return { value: String(value / MIB), suffix: NUMERIC_SETTING_UNITS.mebibytes, multiplier: MIB }
    return { value: String(value), suffix: NUMERIC_SETTING_UNITS.bytes, multiplier: 1 }
  }
  if (unit === 'seconds' && value >= SECONDS_PER_MINUTE && value % SECONDS_PER_MINUTE === 0) {
    return { value: String(value / SECONDS_PER_MINUTE), suffix: NUMERIC_SETTING_UNITS.minutes, multiplier: SECONDS_PER_MINUTE }
  }
  return { value: String(value), suffix: NUMERIC_SETTING_UNITS[unit], multiplier: 1 }
}

export function parseNumericSetting(draft: string, multiplier: number, min: number, max: number): number | null {
  const text = draft.trim()
  if (!DECIMAL_VALUE.test(text)) return null
  const value = Number(text) * multiplier
  if (!Number.isSafeInteger(value)) return null
  return Math.min(max, Math.max(min, value))
}

export function numericRangeHint(min: number, max: number, defaultValue: number, unit: NumericSettingUnit): string {
  const format = (value: number) => {
    const display = numericDisplay(value, unit)
    return `${Number(display.value).toLocaleString(NUMERIC_SETTING_GROUPING_LOCALE)}${display.suffix ? ` ${display.suffix}` : ''}`
  }
  return NUMERIC_SETTING_COPY.rangeHint(format(min), format(max), format(defaultValue))
}
