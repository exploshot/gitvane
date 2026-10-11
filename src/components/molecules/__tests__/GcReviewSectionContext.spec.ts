import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewSectionContext from '@/components/molecules/GcReviewSectionContext.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import { REVIEW_RELATION_KIND_WEIGHTS } from '@/constants/reviewOrder'
import { reviewAnalysis, reviewFile, reviewNodeRanking } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnalysis, ReviewRelation } from '@/types/generated/bindings'

const fileId = 'file-a'
const sectionId = 'entry'
const nodeId = { kind: 'section' as const, fileId, sectionId }

function analysis(symbol: string | null) {
  return reviewAnalysis({
    scope: {
      providerKind: 'gitHub', providerAccountId: 'account-a', providerRepositoryId: 'repository-a',
      pullRequestId: 'pull-request-a', baseOid: '1'.repeat(40), headOid: '2'.repeat(40),
    },
    intent: 'Review the entry', summary: 'One file', confidence: null,
    stacks: [{ id: 'stack-a', title: 'Entry', explanation: 'Start here', fileIds: [fileId] }],
    files: [{
      id: fileId, path: 'src/entry.ts', previousPath: null, reviewPriority: 'primary',
      changeKind: 'runtime', explanation: 'The entry changed', lineCoverage: { kind: 'complete' },
      sectionTree: { branches: [], sections: [{
        id: sectionId, title: 'Entry section', reviewPriority: 'primary', changeKind: 'runtime',
        explanation: 'The entry changed', changedLineRanges: [],
        ranking: reviewNodeRanking({ orderReason: symbol === null
          ? { kind: 'noRelationEvidence' }
          : { kind: 'definesSharedSymbol', symbol, dependentCount: 1 } }),
      }] },
    }],
    fileTree: [{ stackId: 'stack-a', tree: { branches: [] } }],
  })
}

function analysisWithSharedSymbolRelation(): ReviewAnalysis {
  const result = analysis(null)
  const relationKind = 'siblingPath'
  const relation: ReviewRelation = {
    fromNodeId: nodeId,
    toNodeId: { kind: 'file', fileId: 'file-b' },
    kind: relationKind,
    weight: REVIEW_RELATION_KIND_WEIGHTS[relationKind],
    evidence: { kind: 'sharedSymbol', symbol: 'handleRequest' },
  }
  const relatedFile = reviewFile({
    id: 'file-b', path: 'src/related.ts', previousPath: null, reviewPriority: 'secondary',
    changeKind: 'runtime', explanation: 'Related implementation', lineCoverage: { kind: 'complete' },
    sectionTree: null,
  })
  return {
    ...result,
    stacks: result.stacks.map(stack => ({ ...stack, fileIds: [fileId, relatedFile.id] })),
    files: [...result.files, relatedFile],
    relations: [relation],
  }
}

describe('GcReviewSectionContext', () => {
  it('shows a structured symbol when available and omits it when unavailable', async () => {
    const wrapper = mount(GcReviewSectionContext, { props: { analysis: analysis('handleRequest'), nodeId } })
    const headers = wrapper.findAllComponents(GcSectionHeader)
    expect(headers.length).toBeGreaterThan(1)
    expect(headers[0]?.props('variant')).toBe('panel')
    expect(headers.slice(1).every(header => header.props('variant') === 'eyebrow')).toBe(true)
    expect(wrapper.get('.review-section-symbol').text()).toContain(REVIEW_DETAIL_PANE_COPY.symbol)
    expect(wrapper.get('.review-section-symbol code').text()).toBe('handleRequest')

    await wrapper.setProps({ analysis: analysis(null) })
    expect(wrapper.find('.review-section-symbol').exists()).toBe(false)
  })

  it('shows a shared symbol from relation evidence when ranking has no symbol', () => {
    const wrapper = mount(GcReviewSectionContext, {
      props: { analysis: analysisWithSharedSymbolRelation(), nodeId },
    })

    expect(wrapper.get('.review-section-symbol code').text()).toBe('handleRequest')
  })
})
