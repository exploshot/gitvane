import { describe, expect, it } from 'vitest'

import { attentionChip, pullRequestChip } from '@/composables/dashboardSummaryChip'
import { DASHBOARD_SUMMARY_COPY } from '@/constants/dashboardSummary'

describe('pullRequestChip', () => {
  it('shows a plain count with the cache caption when nothing is limited', () => {
    expect(pullRequestChip({ loaded: 4, available: 4, truncated: false, incomplete: false, rateLimited: false }))
      .toEqual({ value: '4', detail: DASHBOARD_SUMMARY_COPY.cached })
  })

  it('shows the settled total when the page limit hides results', () => {
    expect(pullRequestChip({ loaded: 50, available: 120, truncated: false, incomplete: false, rateLimited: false }))
      .toEqual({ value: '120', detail: DASHBOARD_SUMMARY_COPY.newestOnly })
  })

  it('marks a truncated window as newest results only', () => {
    expect(pullRequestChip({ loaded: 30, available: 30, truncated: true, incomplete: false, rateLimited: false }))
      .toEqual({ value: DASHBOARD_SUMMARY_COPY.unknown, detail: DASHBOARD_SUMMARY_COPY.newestOnly })
  })

  it('never pairs a numeric value with a contradicting caption for incomplete results', () => {
    expect(pullRequestChip({ loaded: 0, available: 0, truncated: false, incomplete: true, rateLimited: false }))
      .toEqual({ value: DASHBOARD_SUMMARY_COPY.unknown, detail: DASHBOARD_SUMMARY_COPY.partialCache })
    expect(pullRequestChip({ loaded: 0, available: 0, truncated: false, incomplete: false, rateLimited: false }).value).toBe('0')
  })

  it('names the rate limit instead of an unavailable count', () => {
    expect(pullRequestChip({ loaded: 4, available: 4, truncated: false, incomplete: true, rateLimited: true }))
      .toEqual({ value: DASHBOARD_SUMMARY_COPY.unknown, detail: DASHBOARD_SUMMARY_COPY.rateLimited })
    expect(DASHBOARD_SUMMARY_COPY.rateLimited).not.toBe(DASHBOARD_SUMMARY_COPY.partialCache)
  })

  it('hides a partial count when an account is unavailable', () => {
    expect(pullRequestChip({ loaded: 4, available: 4, truncated: false, incomplete: true, rateLimited: false }))
      .toEqual({ value: DASHBOARD_SUMMARY_COPY.unknown, detail: DASHBOARD_SUMMARY_COPY.partialCache })
  })
})

describe('attentionChip', () => {
  const base = { hasStatus: true, valid: true, refreshing: false, attentionCount: 2, total: 9, unavailable: 0 }

  it('captions a valid count with the repository total', () => {
    expect(attentionChip(base)).toEqual({ value: '2', detail: DASHBOARD_SUMMARY_COPY.currentStatus(9) })
  })

  it('captions a partial count with checked and unavailable repositories', () => {
    expect(attentionChip({ ...base, valid: false, unavailable: 3 }))
      .toEqual({ value: '2', detail: DASHBOARD_SUMMARY_COPY.partialStatus(6) })
  })

  it('shows an unknown value instead of a zero that cannot be trusted', () => {
    expect(attentionChip({ ...base, valid: false, attentionCount: 0, unavailable: 1 }).value).toBe(DASHBOARD_SUMMARY_COPY.unknown)
    expect(attentionChip({ ...base, hasStatus: false }).value).toBe(DASHBOARD_SUMMARY_COPY.unknown)
    expect(attentionChip({ ...base, attentionCount: 0 }).value).toBe('0')
  })
})
