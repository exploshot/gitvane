import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import GcReviewStackRail from '@/components/molecules/GcReviewStackRail.vue'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import { reviewAnalysis, reviewFile, reviewStack } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnalysis, ReviewFile, ReviewStack } from '@/types/generated/bindings'

function file(id: string): ReviewFile {
  return reviewFile({
    id,
    path: `src/${id}.ts`,
    previousPath: null,
    reviewPriority: 'primary',
    changeKind: 'runtime',
    explanation: `The ${id} change.`,
    lineCoverage: { kind: 'complete' },
    sectionTree: null,
  })
}

function stack(id: string): ReviewStack {
  return reviewStack({ id, title: `Stack ${id}`, explanation: `Review ${id} first.`, fileIds: [id] })
}

function analysis(stackCount: number): ReviewAnalysis {
  const stackIds = Array.from({ length: stackCount }, (_, index) => `stack-${index}`)
  return reviewAnalysis({
    scope: {
      providerKind: 'gitHub',
      providerAccountId: 'account-1',
      providerRepositoryId: 'repository-1',
      pullRequestId: 'pull-request-1',
      baseOid: '1'.repeat(40),
      headOid: '2'.repeat(40),
    },
    intent: 'Confirm the request path.',
    summary: 'Inspect every stack.',
    confidence: null,
    stacks: stackIds.map(stack),
    files: stackIds.map(file),
    fileTree: stackIds.map((id) => ({ stackId: id, tree: { branches: [] } })),
  })
}

const STACK_RAIL_FIXTURE_STACKS = 12

beforeEach(() => setActivePinia(createPinia()))

describe('GcReviewStackRail', () => {
  it('renders every stack without an inner max-height box', () => {
    const fixture = analysis(STACK_RAIL_FIXTURE_STACKS)
    expect(fixture.stacks.length).toBeGreaterThan(1)
    const wrapper = mount(GcReviewStackRail, {
      props: { analysis: fixture, selectedStackId: null },
    })

    const root = wrapper.get('.review-stack-rail')
    expect(root.attributes('style')).toBeUndefined()

    const rows = wrapper.findAll('[data-review-stack]').filter((row) => row.attributes('data-review-stack') !== 'all')
    expect(rows).toHaveLength(fixture.stacks.length)
  })

  it('offers an all-stacks row that selects null', async () => {
    const wrapper = mount(GcReviewStackRail, {
      props: { analysis: analysis(2), selectedStackId: 'stack-0' },
    })

    const allRow = wrapper.get('[data-review-stack="all"]')
    expect(allRow.text()).toContain(REVIEW_ANALYSIS_COPY.clearStack)
    await allRow.trigger('click')
    expect(wrapper.emitted('select')?.[0]).toEqual([null])
  })
})
