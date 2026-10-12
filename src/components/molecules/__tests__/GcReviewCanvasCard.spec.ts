import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import GcReviewCanvasCard from '@/components/organisms/GcReviewCanvasCard.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import { useSettingsStore } from '@/stores/settings'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { REVIEW_CANVAS_CARD_PREVIEW_LINES } from '@/constants/reviewCanvas'
import { reviewSection } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnchor, ReviewDensity, ReviewSection } from '@/types/generated/bindings'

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
  it('reads the shared split layout in the preview', () => {
    expect(diffFile.hunks.length).toBeGreaterThan(0)
    useSettingsStore().settings.diffLayout = 'split'
    const wrapper = mount(GcReviewCanvasCard, {
      props: { section: section(), fileId: 'file-1', path, density: '10x', diff: diffFile },
    })
    expect(wrapper.getComponent(GcVirtualDiff).props('mode')).toBe('split')
    expect(wrapper.get('[aria-selected="true"]').text()).toBe('Split')
  })
  it('shows the title and source location with explanation in the accessible label', () => {
    const wrapper = card()
    expect(wrapper.get('.review-canvas-basename').text()).toBe('request.ts')
    expect(wrapper.get('.review-canvas-directory').text()).toBe('src/server/')
    expect(wrapper.get('.review-canvas-path').attributes('title')).toBe('src/server/request.ts:10')
    expect(wrapper.get('.review-canvas-surface').attributes('aria-label')).toContain(section().explanation)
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

  it('keeps the expand control on cards at every detail level', () => {
    const densities: ReviewDensity[] = ['0.1x', '1x', '10x']
    expect(densities.length).toBeGreaterThan(0)
    for (const density of densities) {
      const wrapper = mount(GcReviewCanvasCard, { props: { section: section(), fileId: 'file-1', path, density } })
      expect(wrapper.findAll('.review-canvas-expand')).toHaveLength(1)
      expect(wrapper.get('.review-canvas-expand').attributes('aria-expanded')).toBe('false')
    }
  })

  it('requires a loaded analysis scope before marking', () => {
    const wrapper = card()
    const reviewedButton = wrapper.get('.review-canvas-reviewed')
    expect(reviewedButton.attributes('disabled')).toBeDefined()
  })

  it('fills the expanded-density preview with skeleton lines until its file diff arrives', async () => {
    const wrapper = mount(GcReviewCanvasCard, {
      props: { section: section(), fileId: 'file-1', path, density: '10x', diffLoading: true },
    })
    const preview = wrapper.get('.review-canvas-preview')
    expect(preview.attributes('aria-busy')).toBe('true')
    expect(preview.findAll('.review-canvas-preview-skeleton-line')).toHaveLength(REVIEW_CANVAS_CARD_PREVIEW_LINES)
    expect(preview.get('.review-canvas-preview-pending').attributes('aria-hidden')).toBe('true')

    await wrapper.setProps({ diffLoading: false, diff: diffFile })
    expect(wrapper.get('.review-canvas-preview').element).toBe(preview.element)
    expect(preview.attributes('aria-busy')).toBe('false')
    expect(preview.find('.review-canvas-preview-pending').exists()).toBe(false)
    expect(preview.find('.diff-line-body').exists()).toBe(true)
  })

  it('uses the shared state for an empty loaded preview and omits failed previews', async () => {
    const wrapper = mount(GcReviewCanvasCard, {
      props: { section: section(), fileId: 'file-1', path, density: '10x', diff: { ...diffFile, hunks: [] } },
    })
    expect(wrapper.find('.review-canvas-preview [data-ui="empty-state"]').exists()).toBe(true)
    await wrapper.setProps({ diffError: 'Failed to load diff' })
    expect(wrapper.find('.review-canvas-preview').exists()).toBe(false)
  })

  it('exposes the full-diff action for every section card', async () => {
    const wrapper = card()
    expect(wrapper.get('.review-canvas-actions').find('.review-canvas-open-detail').exists()).toBe(true)
    const button = wrapper.get('.review-canvas-open-detail')
    expect(button.attributes('aria-label')).toBe('Open full diff')
    expect(button.attributes('title')).toBe('Open full diff')
    await button.trigger('click')
    expect(wrapper.emitted('openDetail')?.[0]?.[0]).toBe(button.element)
  })
})
