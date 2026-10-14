import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { NUMERIC_SETTING_COPY, NUMERIC_SETTING_GROUPING_LOCALE, NUMERIC_SETTING_UNITS } from '@/constants/settings'

export type NumericSettingUnit = 'count' | 'cores' | 'bytes' | 'seconds' | 'milliseconds'

const KIB = 1024
const MIB = KIB * KIB
const GIB = MIB * KIB
const SECONDS_PER_MINUTE = 60
const MINUTES_PER_HOUR = 60
const HOURS_PER_DAY = 24
const SECONDS_PER_HOUR = SECONDS_PER_MINUTE * MINUTES_PER_HOUR
const SECONDS_PER_DAY = SECONDS_PER_HOUR * HOURS_PER_DAY
const DECIMAL_VALUE = /^(?:\d+)(?:\.\d+)?$/
type UnitLabel = keyof typeof NUMERIC_SETTING_UNITS

function unitSuffix(value: number, unit: UnitLabel): string {
  const labels = NUMERIC_SETTING_UNITS[unit]
  return value === 1 ? labels.singular : labels.plural
}

function displayInUnit(value: number, multiplier: number, unit: UnitLabel): { value: string; suffix: string; multiplier: number } {
  const converted = value / multiplier
  return { value: String(converted), suffix: unitSuffix(converted, unit), multiplier }
}

export function groupedNumericValue(value: string): string {
  const [integer, fraction] = value.split('.')
  const grouped = Number(integer).toLocaleString(NUMERIC_SETTING_GROUPING_LOCALE)
  return fraction === undefined ? grouped : `${grouped}.${fraction}`
}

export function numericDisplay(value: number, unit: NumericSettingUnit): { value: string; suffix: string; multiplier: number } {
  if (unit === 'bytes') {
    if (value >= GIB && value % GIB === 0) return displayInUnit(value, GIB, 'gibibytes')
    if (value >= MIB) return displayInUnit(value, MIB, 'mebibytes')
    return displayInUnit(value, 1, 'bytes')
  }
  if (unit === 'seconds' && value >= SECONDS_PER_DAY && value % SECONDS_PER_HOUR === 0) return displayInUnit(value, SECONDS_PER_HOUR, 'hours')
  if (unit === 'seconds' && value >= SECONDS_PER_MINUTE && value % SECONDS_PER_MINUTE === 0) {
    return displayInUnit(value, SECONDS_PER_MINUTE, 'minutes')
  }
  if (unit === 'milliseconds' && value >= MILLISECONDS_PER_SECOND) {
    return displayInUnit(value, MILLISECONDS_PER_SECOND, 'seconds')
  }
  return displayInUnit(value, 1, unit)
}

export function parseNumericSetting(draft: string, multiplier: number, min: number, max: number): number | null {
  const text = draft.trim()
  if (!DECIMAL_VALUE.test(text)) return null
  const value = Number(text) * multiplier
  if (!Number.isSafeInteger(value)) return null
  return Math.min(max, Math.max(min, value))
}

export function numericRangeHint(min: number, max: number, defaultValue: number, unit: NumericSettingUnit): string {
  const withSuffix = (display: ReturnType<typeof numericDisplay>) =>
    `${groupedNumericValue(display.value)}${display.suffix ? ` ${display.suffix}` : ''}`
  const lower = numericDisplay(min, unit)
  const upper = numericDisplay(max, unit)
  const lowerText = lower.multiplier === upper.multiplier ? groupedNumericValue(lower.value) : withSuffix(lower)
  return NUMERIC_SETTING_COPY.rangeHint(lowerText, withSuffix(upper), withSuffix(numericDisplay(defaultValue, unit)))
}
