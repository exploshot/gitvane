import { NUMERIC_SETTING_COPY, NUMERIC_SETTING_GROUPING_LOCALE, NUMERIC_SETTING_UNITS } from '@/constants/settings'

export type NumericSettingUnit = 'count' | 'cores' | 'bytes' | 'seconds' | 'milliseconds'

const KIB = 1024
const MIB = KIB * KIB
const GIB = MIB * KIB
const SECONDS_PER_MINUTE = 60
const MILLISECONDS_PER_SECOND = 1000
const DECIMAL_VALUE = /^(?:\d+)(?:\.\d+)?$/

export function groupedNumericValue(value: string): string {
  const [integer, fraction] = value.split('.')
  const grouped = Number(integer).toLocaleString(NUMERIC_SETTING_GROUPING_LOCALE)
  return fraction === undefined ? grouped : `${grouped}.${fraction}`
}

export function numericDisplay(value: number, unit: NumericSettingUnit): { value: string; suffix: string; multiplier: number } {
  if (unit === 'bytes') {
    if (value >= GIB && value % GIB === 0) return { value: String(value / GIB), suffix: NUMERIC_SETTING_UNITS.gibibytes, multiplier: GIB }
    if (value >= MIB) return { value: String(value / MIB), suffix: NUMERIC_SETTING_UNITS.mebibytes, multiplier: MIB }
    return { value: String(value), suffix: NUMERIC_SETTING_UNITS.bytes, multiplier: 1 }
  }
  if (unit === 'seconds' && value >= SECONDS_PER_MINUTE && value % SECONDS_PER_MINUTE === 0) {
    return { value: String(value / SECONDS_PER_MINUTE), suffix: NUMERIC_SETTING_UNITS.minutes, multiplier: SECONDS_PER_MINUTE }
  }
  if (unit === 'milliseconds' && value >= MILLISECONDS_PER_SECOND) {
    return { value: String(value / MILLISECONDS_PER_SECOND), suffix: NUMERIC_SETTING_UNITS.seconds, multiplier: MILLISECONDS_PER_SECOND }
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
  const rangeMultiplier = unit === 'bytes' && max >= MIB ? MIB
    : unit === 'seconds' && max >= SECONDS_PER_MINUTE ? SECONDS_PER_MINUTE
      : unit === 'milliseconds' && max >= MILLISECONDS_PER_SECOND ? MILLISECONDS_PER_SECOND : 1
  const suffix = unit === 'bytes' && rangeMultiplier === MIB ? NUMERIC_SETTING_UNITS.mebibytes
    : unit === 'seconds' && rangeMultiplier === SECONDS_PER_MINUTE ? NUMERIC_SETTING_UNITS.minutes
      : unit === 'milliseconds' && rangeMultiplier === MILLISECONDS_PER_SECOND ? NUMERIC_SETTING_UNITS.seconds
        : NUMERIC_SETTING_UNITS[unit]
  const format = (value: number) => {
    const converted = value / rangeMultiplier
    const text = unit === 'seconds' && value % rangeMultiplier !== 0
      ? `${value}/${rangeMultiplier}`
      : Number.isInteger(converted) ? String(converted)
        : converted.toLocaleString(NUMERIC_SETTING_GROUPING_LOCALE, { maximumFractionDigits: 20, useGrouping: false })
    return `${text.includes('/') ? text : groupedNumericValue(text)}${suffix ? ` ${suffix}` : ''}`
  }
  return NUMERIC_SETTING_COPY.rangeHint(format(min), format(max), format(defaultValue))
}
