import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'

import GcOwnershipGaps from '@/components/molecules/GcOwnershipGaps.vue'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'

it('keeps absent CODEOWNERS in the panel and read failures outside it', () => {
  const absent = mount(GcOwnershipGaps, { props: { result: { state: 'absent' } } })
  expect(absent.text()).toContain(REVIEW_ANALYSIS_COPY.ownersAbsent)
  expect(absent.findAll('.review-analysis-owners-unavailable')).toHaveLength(0)

  const failed = mount(GcOwnershipGaps, { props: {
    result: { state: 'readError', reason: 'read failed' },
  } })
  expect(failed.props('result')?.state).toBe('readError')
  expect(failed.text()).not.toContain('read failed')
  expect(failed.findAll('[role="status"]')).toHaveLength(0)
})
