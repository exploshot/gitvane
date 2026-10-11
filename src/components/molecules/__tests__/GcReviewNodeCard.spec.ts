import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import GcReviewNodeCard from '@/components/organisms/GcReviewNodeCard.vue'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_CHANGE_KIND_LABELS,
  REVIEW_NODE_PREVIEW_LINES,
  REVIEW_PRIORITY_LABELS,
} from '@/constants/reviewAnalysis'
import { reviewSection } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnchor, ReviewSection } from '@/types/generated/bindings'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)
const path = 'src/request.ts'

function anchor(lineStart: number, lineEnd: number): ReviewAnchor {
  return { filePath: path, side: 'new', lineStart, lineEnd, baseOid, headOid, contextHash: digest, targetHash: digest }
}

function section(): ReviewSection {
  return reviewSection({
    id: 'handler',
    title: 'Request handler',
    reviewPriority: 'primary',
    changeKind: 'runtime',
    explanation: 'Check the changed validation branch.',
    changedLineRanges: [anchor(14, 16), anchor(21, 21), anchor(30, 34), anchor(40, 41), anchor(55, 55)],
  })
}

function card(expanded: boolean, selectedAnchor: ReviewAnchor | null = null) {
  return mount(GcReviewNodeCard, { props: { path, fileId: 'file-1', section: section(), expanded, selectedAnchor } })
}

beforeEach(() => setActivePinia(createPinia()))

describe('GcReviewNodeCard', () => {
  it('caps the collapsed preview at a single changed range', () => {
    const wrapper = card(false)
    expect(section().changedLineRanges.length).toBeGreaterThan(REVIEW_NODE_PREVIEW_LINES)
    expect(wrapper.findAll('[aria-label^="Go to line"]')).toHaveLength(1)
    expect(wrapper.text()).not.toContain(section().explanation)
  })

  it('caps the expanded preview and reveals the rest on request', async () => {
    const wrapper = card(true)
    const total = section().changedLineRanges.length
    expect(wrapper.findAll('[aria-label^="Go to line"]')).toHaveLength(REVIEW_NODE_PREVIEW_LINES)
    const more = wrapper.get('.review-node-more')
    expect(more.text()).toBe(REVIEW_ANALYSIS_COPY.moreAnchors(total - REVIEW_NODE_PREVIEW_LINES))
    await more.trigger('click')
    expect(wrapper.findAll('[aria-label^="Go to line"]')).toHaveLength(total)
    expect(wrapper.find('.review-node-more').exists()).toBe(false)
    expect(wrapper.text()).toContain(section().explanation)
  })

  it('names its kind and priority', () => {
    const text = card(true).text()
    expect(text).toContain(REVIEW_CHANGE_KIND_LABELS.runtime)
    expect(text).toContain(REVIEW_PRIORITY_LABELS.primary)
  })

  it('marks the anchor the diff is showing', () => {
    const wrapper = card(true, anchor(21, 21))
    const selected = wrapper.findAll('[data-review-anchor-selected="true"]')
    expect(selected).toHaveLength(1)
    expect(selected[0]?.attributes('aria-label')).toBe(REVIEW_ANALYSIS_COPY.selectAnchor(21, 21))
  })

  it('emits the exact anchor and a disclosure toggle', async () => {
    const wrapper = card(true)
    await wrapper.get(`[aria-label="${REVIEW_ANALYSIS_COPY.selectAnchor(14, 16)}"]`).trigger('click')
    expect(wrapper.emitted('selectAnchor')?.[0]?.[0]).toEqual(anchor(14, 16))
    await wrapper.get(`[aria-label="${REVIEW_ANALYSIS_COPY.toggleSection('Request handler', true)}"]`).trigger('click')
    expect(wrapper.emitted('toggle')).toHaveLength(1)
  })
})
