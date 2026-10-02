import { describe, expect, it } from 'vitest'

import { DASHBOARD_ATTENTION_COPY, DASHBOARD_ROW_COPY } from '@/constants/dashboard'
import { DASHBOARD_SUMMARY_COPY } from '@/constants/dashboardSummary'

describe('dashboard summary copy', () => {
  it('states exact repository coverage and explains a partial pull request count', () => {
    expect(DASHBOARD_SUMMARY_COPY.checked(7, 9)).toBe('7 of 9 repositories checked')
    expect(DASHBOARD_SUMMARY_COPY.more(3)).toBe('3 pull requests shown')
    expect(DASHBOARD_SUMMARY_COPY.moreCached).toBe('More pull requests may be available')
    expect(DASHBOARD_SUMMARY_COPY.partialStatus(2, 9)).toBe('2 of 9 repositories could not be checked')
  })

  it('labels recent repository freshness and unavailable paths in plain language', () => {
    expect(DASHBOARD_ROW_COPY.action).toBe('Open / last checked')
    expect(DASHBOARD_ATTENTION_COPY.incomplete(2)).toBe('2 repositories could not be checked.')
    expect(DASHBOARD_ATTENTION_COPY.showIncomplete(2)).toBe('Show 2 repositories that could not be checked')
    expect(DASHBOARD_ATTENTION_COPY.showIncomplete(1)).toBe('Show 1 repository that could not be checked')
  })
})
