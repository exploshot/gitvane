import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewModeTabs from '@/components/molecules/GcReviewModeTabs.vue'
import { REVIEW_MODES, REVIEW_MODE_COPY, REVIEW_MODE_TABS_COPY } from '@/constants/reviewAnalysis'
import type { ReviewMode } from '@/constants/reviewAnalysis'

function tabs(props: { mode?: ReviewMode; planReady?: boolean; working?: boolean } = {}) {
  return mount(GcReviewModeTabs, { props: { mode: props.mode ?? 'files', ...props } })
}

describe('GcReviewModeTabs', () => {
  it('offers one tab per declared review mode', () => {
    expect(REVIEW_MODES.length).toBeGreaterThan(1)
    const wrapper = tabs()
    const controls = wrapper.findAll<HTMLElement>('[role="tab"]')
    expect(controls).toHaveLength(REVIEW_MODES.length)
    expect(controls.map((control) => control.attributes('data-review-mode'))).toEqual([...REVIEW_MODES])
    expect(controls.map((control) => control.attributes('aria-label')))
      .toEqual(REVIEW_MODES.map((mode) => REVIEW_MODE_TABS_COPY.select(REVIEW_MODE_COPY[mode])))
    expect(wrapper.get('[role="tablist"]').attributes('aria-label')).toBe(REVIEW_MODE_TABS_COPY.label)
  })

  it.each(REVIEW_MODES)('marks %s selected and keeps it the only tab stop', (mode) => {
    const controls = tabs({ mode }).findAll('[role="tab"]')
    const selected = controls.filter((control) => control.attributes('aria-selected') === 'true')
    expect(selected).toHaveLength(1)
    expect(selected[0]?.attributes('data-review-mode')).toBe(mode)
    expect(controls.filter((control) => control.attributes('tabindex') === '0')).toHaveLength(1)
  })

  it.each(REVIEW_MODES)('asks the parent for %s', async (mode) => {
    const wrapper = tabs({ mode: 'files' })
    await wrapper.get(`[data-review-mode="${mode}"]`).trigger('click')
    expect(wrapper.emitted('update:mode')?.[0]).toEqual([mode])
  })

  it('moves focus and selection with arrow, Home, and End keys', async () => {
    expect(REVIEW_MODES).toHaveLength(2)
    const wrapper = mount(GcReviewModeTabs, { props: { mode: REVIEW_MODES[0]! }, attachTo: document.body })
    const controls = wrapper.findAll<HTMLElement>('[role="tab"]')
    expect(controls).toHaveLength(REVIEW_MODES.length)
    expect(controls.map((control) => control.attributes('tabindex'))).toEqual(['0', '-1'])

    controls[0]!.element.focus()
    await controls[0]!.trigger('keydown', { key: 'ArrowRight' })
    expect(document.activeElement).toBe(controls[1]!.element)
    expect(wrapper.emitted('update:mode')?.at(-1)).toEqual([REVIEW_MODES[1]])
    await wrapper.setProps({ mode: REVIEW_MODES[1]! })
    expect(controls.map((control) => control.attributes('tabindex'))).toEqual(['-1', '0'])

    await controls[1]!.trigger('keydown', { key: 'ArrowRight' })
    expect(document.activeElement).toBe(controls[0]!.element)
    expect(wrapper.emitted('update:mode')?.at(-1)).toEqual([REVIEW_MODES[0]])
    await wrapper.setProps({ mode: REVIEW_MODES[0]! })

    await controls[0]!.trigger('keydown', { key: 'ArrowLeft' })
    expect(document.activeElement).toBe(controls[1]!.element)
    await controls[1]!.trigger('keydown', { key: 'Home' })
    expect(document.activeElement).toBe(controls[0]!.element)
    await controls[0]!.trigger('keydown', { key: 'End' })
    expect(document.activeElement).toBe(controls[1]!.element)
    wrapper.unmount()
  })

  it('hints at the constellation only once a plan exists or is being prepared', () => {
    expect(tabs().find('.review-mode-hint').exists()).toBe(false)
    const ready = tabs({ planReady: true })
    expect(ready.findAll('.review-mode-hint')).toHaveLength(1)
    expect(ready.get('[data-review-mode="constellation"]').text()).toContain(REVIEW_MODE_TABS_COPY.offer)
    expect(ready.get('[data-review-mode="files"]').text()).toBe(REVIEW_MODE_COPY.files)
    const working = tabs({ planReady: true, working: true })
    expect(working.get('[data-review-mode="constellation"]').text()).toContain(REVIEW_MODE_TABS_COPY.working)
    expect(working.text()).not.toContain(REVIEW_MODE_TABS_COPY.offer)
  })
})
