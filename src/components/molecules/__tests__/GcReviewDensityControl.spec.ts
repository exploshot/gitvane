import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewDensityControl from '@/components/molecules/GcReviewDensityControl.vue'
import { REVIEW_DENSITY_COPY, REVIEW_DENSITY_OPTIONS } from '@/constants/reviewAnalysis'
import type { ReviewDensity } from '@/types/generated/bindings'

function control(density: ReviewDensity = '1x', shown = 12, folded = 3) {
  return mount(GcReviewDensityControl, { props: { density, shown, folded, busy: false } })
}

describe('GcReviewDensityControl', () => {
  it('labels the three levels Skim, Standard and Everything', () => {
    const text = control().text()
    expect(text).toContain('Skim')
    expect(text).toContain('Standard')
    expect(text).toContain('Everything')
    expect(text).not.toContain('0.1x')
    expect(text).not.toContain('10x')
  })

  it('emits the unchanged DTO value for each label', async () => {
    const wrapper = control('1x')
    const options = wrapper.findAll('[role="tab"]')
    expect(REVIEW_DENSITY_OPTIONS.length).toBeGreaterThan(1)
    expect(options).toHaveLength(REVIEW_DENSITY_OPTIONS.length)
    await options[0]?.trigger('click')
    await options[2]?.trigger('click')
    expect(wrapper.emitted('update:density')).toEqual([['0.1x'], ['10x']])
  })

  it('shows the live shown/folded count', () => {
    expect(control('1x', 12, 3).text()).toContain(REVIEW_DENSITY_COPY.shownFolded(12, 3))
    expect(control('10x', 15, 0).text()).toContain(REVIEW_DENSITY_COPY.shownFolded(15, 0))
  })

  it('states the empty folded count once at Everything detail', () => {
    const wrapper = control('10x', 15, 0)
    const lines = wrapper.findAll('.review-density-hint, .review-density-count')
    expect(lines.length).toBeGreaterThan(0)
    expect(lines.filter(line => line.text().includes('Nothing folded') || line.text().includes('Nothing is folded'))).toHaveLength(0)
    expect(wrapper.get('.review-density-count').text()).toBe(REVIEW_DENSITY_COPY.shownFolded(15, 0))
    expect(wrapper.find('.review-density-hint').exists()).toBe(false)
  })

  it('exposes a tablist with arrow-key selection', async () => {
    const wrapper = control('1x')
    const group = wrapper.get('[role="tablist"]')
    expect(group.attributes('aria-label')).toBe(REVIEW_DENSITY_COPY.groupLabel)

    const options = wrapper.findAll('[role="tab"]')
    expect(options.map((option) => option.attributes('tabindex'))).toEqual(['-1', '0', '-1'])

    await options[1]?.trigger('keydown', { key: 'ArrowRight' })
    expect(wrapper.emitted('update:density')?.[0]).toEqual(['10x'])
  })

  it('moves focus with the arrow keys and keeps the selected tab stop', async () => {
    const wrapper = mount(GcReviewDensityControl, {
      props: { density: '1x', shown: 12, folded: 3, busy: false },
      attachTo: document.body,
    })

    try {
      const selected = wrapper.get<HTMLElement>('[role="tab"][aria-selected="true"]')
      const options = wrapper.findAll('[role="tab"]')
      selected.element.focus()
      expect(document.activeElement).toBe(selected.element)

      await selected.trigger('keydown', { key: 'ArrowRight' })
      expect(wrapper.emitted('update:density')?.[0]).toEqual(['10x'])
      expect(document.activeElement).toBe(options[2]?.element)
      expect(wrapper.get('[role="tab"][aria-selected="true"]').element).toBe(selected.element)

      await selected.trigger('keydown', { key: 'ArrowLeft' })
      expect(wrapper.emitted('update:density')?.[1]).toEqual(['0.1x'])
      expect(document.activeElement).toBe(options[0]?.element)

      await wrapper.setProps({ density: '10x' })
      expect(wrapper.get('[role="tab"][aria-selected="true"]').element).toBe(options[2]?.element)
      expect(options.map((option) => option.attributes('tabindex'))).toEqual(['-1', '-1', '0'])

      await options[2]?.trigger('keydown', { key: 'ArrowLeft' })
      expect(wrapper.emitted('update:density')?.[2]).toEqual(['1x'])

      await wrapper.setProps({ density: '1x' })
      expect(wrapper.get('[role="tab"][aria-selected="true"]').element).toBe(selected.element)
    } finally {
      wrapper.unmount()
    }
  })
})
