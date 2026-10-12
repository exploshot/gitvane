import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcReviewShortcutSheet from '@/components/organisms/GcReviewShortcutSheet.vue'
import { REVIEW_SHORTCUT_SHEET_COPY } from '@/constants/reviewAnalysis'
import { REVIEW_SHORTCUTS, REVIEW_SHORTCUT_GROUP_COPY, REVIEW_SHORTCUT_GROUP_ORDER } from '@/constants/reviewShortcuts'

const boundShortcuts = REVIEW_SHORTCUTS.filter((shortcut) => shortcut.keys.length > 0)

describe('GcReviewShortcutSheet', () => {
  it('stays out of the tree while closed', () => {
    const wrapper = mount(GcReviewShortcutSheet, { props: { open: false } })
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
  })

  it('lists every bound shortcut under its group heading', () => {
    expect(boundShortcuts.length).toBeGreaterThan(15)
    const wrapper = mount(GcReviewShortcutSheet, { props: { open: true }, global: { stubs: { teleport: true } } })

    const dialog = wrapper.get('[role="dialog"]')
    expect(dialog.attributes('aria-modal')).toBe('true')
    expect(wrapper.get(`#${dialog.attributes('aria-labelledby')}`).text()).toBe(REVIEW_SHORTCUT_SHEET_COPY.title)

    const rows = wrapper.findAll('[data-review-shortcut]')
    expect(rows).toHaveLength(boundShortcuts.length)
    for (const shortcut of boundShortcuts) {
      const row = wrapper.get(`[data-review-shortcut="${shortcut.id}"]`)
      expect(row.text()).toContain(shortcut.description)
    }

    const headings = wrapper.findAll('h3').map((heading) => heading.text())
    const expectedGroups = REVIEW_SHORTCUT_GROUP_ORDER
      .filter((group) => boundShortcuts.some((shortcut) => shortcut.group === group))
      .map((group) => REVIEW_SHORTCUT_GROUP_COPY[group])
    expect(expectedGroups.length).toBeGreaterThan(1)
    expect(headings).toEqual(expectedGroups)
  })

  it('omits shortcuts that declare no key', () => {
    const unbound = REVIEW_SHORTCUTS.filter((shortcut) => shortcut.keys.length === 0)
    expect(unbound.length).toBeGreaterThan(0)
    const wrapper = mount(GcReviewShortcutSheet, { props: { open: true }, global: { stubs: { teleport: true } } })
    for (const shortcut of unbound) {
      expect(wrapper.find(`[data-review-shortcut="${shortcut.id}"]`).exists()).toBe(false)
    }
  })

  it('closes on Escape and on the close control', async () => {
    const wrapper = mount(GcReviewShortcutSheet, { props: { open: true }, attachTo: document.body, global: { stubs: { teleport: true } } })

    await wrapper.get('[role="dialog"]').trigger('keydown', { key: 'Escape' })
    expect(wrapper.emitted('close')).toHaveLength(1)

    await wrapper.get(`[aria-label="${REVIEW_SHORTCUT_SHEET_COPY.closeLabel}"]`).trigger('click')
    expect(wrapper.emitted('close')).toHaveLength(2)
    wrapper.unmount()
  })

  it('keeps Tab inside the dialog', async () => {
    const wrapper = mount(GcReviewShortcutSheet, { props: { open: true }, attachTo: document.body, global: { stubs: { teleport: true } } })
    await wrapper.vm.$nextTick()

    const close = wrapper.get(`[aria-label="${REVIEW_SHORTCUT_SHEET_COPY.closeLabel}"]`)
    expect(document.activeElement).toBe(close.element)
    await wrapper.get('[role="dialog"]').trigger('keydown', { key: 'Tab' })
    expect(wrapper.get('[role="dialog"]').element.contains(document.activeElement)).toBe(true)
    wrapper.unmount()
  })
})
