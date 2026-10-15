import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'

import GcOwnershipGaps from '@/components/molecules/GcOwnershipGaps.vue'
import { OWNERSHIP_SYNTAX_UNKNOWN_REASON, REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'

it('keeps absent CODEOWNERS in the panel and read failures outside it', () => {
  const absent = mount(GcOwnershipGaps, { props: { result: { state: 'absent' }, repositoryAvailable: true } })
  expect(absent.text()).toContain(REVIEW_ANALYSIS_COPY.ownersAbsent)
  expect(absent.findAll('.review-analysis-inline-hint')).toHaveLength(1)
  expect(absent.get('.review-analysis-inline-hint').attributes('role')).toBe('status')
  expect(absent.findAll('.review-analysis-owners-unavailable')).toHaveLength(0)

  const failed = mount(GcOwnershipGaps, { props: {
    result: { state: 'readError', reason: 'read failed' }, repositoryAvailable: true,
  } })
  expect(failed.props('result')?.state).toBe('readError')
  expect(failed.text()).not.toContain('read failed')
  expect(failed.findAll('[role="status"]')).toHaveLength(0)

  const unavailable = mount(GcOwnershipGaps, { props: {
    result: { state: 'unavailable', reason: OWNERSHIP_SYNTAX_UNKNOWN_REASON }, repositoryAvailable: true,
  } })
  expect(unavailable.findAll('.review-analysis-inline-hint')).toHaveLength(1)
  expect(unavailable.get('.review-analysis-inline-hint').text()).toBe(REVIEW_ANALYSIS_COPY.ownersUnavailable)

  const missingRepository = mount(GcOwnershipGaps, { props: {
    result: { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }, repositoryAvailable: false,
  } })
  expect(missingRepository.props('repositoryAvailable')).toBe(false)
  expect(missingRepository.findAll('.review-analysis-inline-hint')).toHaveLength(0)
})
