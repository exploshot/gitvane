import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { REPOSITORY_COPY } from '@/constants/copy'
import { UI_LOCALE } from '@/constants/locale'
import { RELATIVE_TIME_LONGEST_UNIT, RELATIVE_TIME_NOW_SECONDS, RELATIVE_TIME_UNITS } from '@/constants/repositoryView'

const longFormatter = new Intl.RelativeTimeFormat(UI_LOCALE, { numeric: 'auto' })

function elapsedSeconds(timestampSeconds: number, nowMilliseconds: number): number {
  return Math.max(0, Math.floor(nowMilliseconds / MILLISECONDS_PER_SECOND) - timestampSeconds)
}

function unitFor(elapsed: number): typeof RELATIVE_TIME_LONGEST_UNIT {
  return RELATIVE_TIME_UNITS.find((candidate) => elapsed < candidate.limitSeconds) ?? RELATIVE_TIME_LONGEST_UNIT
}

export function relativeShort(timestampSeconds: number, nowMilliseconds: number): string {
  const elapsed = elapsedSeconds(timestampSeconds, nowMilliseconds)
  if (elapsed < RELATIVE_TIME_NOW_SECONDS) return REPOSITORY_COPY.now
  const unit = unitFor(elapsed)
  return REPOSITORY_COPY.elapsed(Math.floor(elapsed / unit.divisorSeconds), unit.suffix)
}

export function relativeLong(timestampSeconds: number, nowMilliseconds: number): string {
  const elapsed = elapsedSeconds(timestampSeconds, nowMilliseconds)
  if (elapsed < RELATIVE_TIME_NOW_SECONDS) return REPOSITORY_COPY.now
  const unit = unitFor(elapsed)
  return longFormatter.format(-Math.floor(elapsed / unit.divisorSeconds), unit.unit)
}
