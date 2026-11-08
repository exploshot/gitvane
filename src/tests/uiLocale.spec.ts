import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { afterAll, describe, expect, it, vi } from 'vitest'

import { relativeLong, relativeShort } from '@/composables/useRelativeTime'
import { UI_LOCALE } from '@/constants/locale'

const germanHost = vi.hoisted(() => {
  const locale = 'de-DE'
  const NativeDateTimeFormat = Intl.DateTimeFormat
  const NativeRelativeTimeFormat = Intl.RelativeTimeFormat
  return {
    dateFormat: vi.spyOn(Intl, 'DateTimeFormat').mockImplementation((requested, options) =>
      new NativeDateTimeFormat(requested === undefined ? locale : requested, options)),
    relativeFormat: vi.spyOn(Intl, 'RelativeTimeFormat').mockImplementation((requested, options) =>
      new NativeRelativeTimeFormat(requested === undefined ? locale : requested, options)),
  }
})

const DAYS_AGO = 21
const SECONDS_PER_DAY = 86_400
const NOW_MILLISECONDS = 1_700_000_000_000

afterAll(() => {
  germanHost.dateFormat.mockRestore()
  germanHost.relativeFormat.mockRestore()
})

describe('English UI formatting on a German host', () => {
  it('spells relative commit time in English beside the English short form', () => {
    const timestampSeconds = NOW_MILLISECONDS / MILLISECONDS_PER_SECOND - DAYS_AGO * SECONDS_PER_DAY

    expect(germanHost.relativeFormat).toHaveBeenCalledWith(UI_LOCALE, { numeric: 'auto' })
    expect(relativeLong(timestampSeconds, NOW_MILLISECONDS)).toBe('21 days ago')
    expect(relativeShort(timestampSeconds, NOW_MILLISECONDS)).toBe('21d ago')
  })
})
