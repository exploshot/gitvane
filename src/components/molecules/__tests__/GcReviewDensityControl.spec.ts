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
    const options = wrapper.findAll('[role="radio"]')
    expect(options).toHaveLength(REVIEW_DENSITY_OPTIONS.length)
    await options[0]?.trigger('click')
    await options[2]?.trigger('click')
    expect(wrapper.emitted('update:density')).toEqual([['0.1x'], ['10x']])
  })

  it('shows the live shown/folded count', () => {
    expect(control('1x', 12, 3).text()).toContain(REVIEW_DENSITY_COPY.shownFolded(12, 3))
    expect(control('10x', 15, 0).text()).toContain(REVIEW_DENSITY_COPY.foldedNone)
  })

  it('exposes a radiogroup with arrow-key selection', async () => {
    const wrapper = control('1x')
    const group = wrapper.get('[role="radiogroup"]')
    expect(group.attributes('aria-label')).toBe(REVIEW_DENSITY_COPY.groupLabel)

    const options = wrapper.findAll('[role="radio"]')
    expect(options.map((option) => option.attributes('tabindex'))).toEqual(['-1', '0', '-1'])

    await options[1]?.trigger('keydown', { key: 'ArrowRight' })
    expect(wrapper.emitted('update:density')?.[0]).toEqual(['10x'])
  })

  it('keeps focus with the checked radio while a request is pending or fails', async () => {
    const wrapper = mount(GcReviewDensityControl, {
      props: { density: '1x', shown: 12, folded: 3, busy: false },
      attachTo: document.body,
    })

    try {
      const selected = wrapper.get<HTMLElement>('[role="radio"][aria-checked="true"]')
      const options = wrapper.findAll('[role="radio"]')
      selected.element.focus()
      expect(document.activeElement).toBe(selected.element)

      await selected.trigger('keydown', { key: 'ArrowRight' })
      expect(wrapper.emitted('update:density')?.[0]).toEqual(['10x'])
      expect(document.activeElement).toBe(selected.element)
      expect(wrapper.get('[role="radio"][aria-checked="true"]').element).toBe(selected.element)

      await selected.trigger('keydown', { key: 'ArrowLeft' })
      expect(wrapper.emitted('update:density')?.[1]).toEqual(['0.1x'])
      expect(document.activeElement).toBe(selected.element)

      await wrapper.setProps({ density: '10x' })
      expect(wrapper.get('[role="radio"][aria-checked="true"]').element).toBe(document.activeElement)
      expect(options.map((option) => option.attributes('tabindex'))).toEqual(['-1', '-1', '0'])

      await options[2]?.trigger('keydown', { key: 'ArrowLeft' })
      expect(wrapper.emitted('update:density')?.[2]).toEqual(['1x'])

      await wrapper.setProps({ density: '1x' })
      expect(wrapper.get('[role="radio"][aria-checked="true"]').element).toBe(document.activeElement)
    } finally {
      wrapper.unmount()
    }
  })
})
