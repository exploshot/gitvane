import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import GcReviewCanvasCard from '@/components/molecules/GcReviewCanvasCard.vue'
import { reviewSection } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnchor, ReviewSection } from '@/types/generated/bindings'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)
const path = 'src/server/request.ts'

function anchor(side: 'old' | 'new', lineStart: number, lineEnd: number): ReviewAnchor {
  return { filePath: path, side, lineStart, lineEnd, baseOid, headOid, contextHash: digest, targetHash: digest }
}

function section(): ReviewSection {
  return reviewSection({
    id: 'handler',
    title: 'Validate the request payload',
    reviewPriority: 'primary',
    changeKind: 'runtime',
    explanation: 'The handler now rejects a payload missing the tenant header before touching the database.',
    changedLineRanges: [anchor('new', 10, 27), anchor('old', 4, 5)],
  })
}

function card() {
  return mount(GcReviewCanvasCard, { props: { section: section(), fileId: 'file-1', path } })
}

beforeEach(() => setActivePinia(createPinia()))

describe('GcReviewCanvasCard', () => {
  it('shows the file path, anchors and diffstat, with the explanation demoted', () => {
    const wrapper = card()

    expect(wrapper.get('.review-canvas-basename').text()).toBe('request.ts')
    expect(wrapper.get('.review-canvas-dirname').text()).toBe('src/server')
    expect(wrapper.get('.review-canvas-added').text()).toBe('+18')
    expect(wrapper.get('.review-canvas-removed').text()).toContain('2')

    const surfaceLabel = wrapper.get('[aria-label]').attributes('aria-label') ?? ''
    expect(surfaceLabel).toContain(section().title)

    expect(wrapper.get('.review-canvas-title').text()).toBe(section().title)
    expect(wrapper.get('.review-canvas-explanation').text()).toBe(section().explanation)
  })

  it('exposes step and expand affordances without implementing their behaviour', async () => {
    const wrapper = card()
    await wrapper.get('.review-canvas-step-next').trigger('click')
    await wrapper.get('.review-canvas-step-prev').trigger('click')
    expect(wrapper.emitted('stepNext')).toHaveLength(1)
    expect(wrapper.emitted('stepPrev')).toHaveLength(1)

    await wrapper.get('.review-canvas-expand').trigger('click')
    expect(wrapper.emitted('update:expanded')?.[0]).toEqual([true])
  })

  it('requires a loaded analysis scope before marking', () => {
    const wrapper = card()
    const reviewedButton = wrapper.get('.review-canvas-reviewed')
    expect(reviewedButton.attributes('disabled')).toBeDefined()
  })

  it('exposes the long-diff action in the card header when available', async () => {
    const wrapper = mount(GcReviewCanvasCard, { props: { section: section(), fileId: 'file-1', path, fullDetailAvailable: true } })
    expect(wrapper.get('.review-canvas-actions').find('.review-canvas-open-detail').exists()).toBe(true)
    const button = wrapper.get('.review-canvas-open-detail')
    expect(button.attributes('aria-label')).toBe('Open full diff')
    expect(button.attributes('title')).toBe('Open full diff')
    await button.trigger('click')
    expect(wrapper.emitted('openDetail')?.[0]?.[0]).toBe(button.element)
  })
})
