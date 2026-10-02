import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { h, nextTick } from 'vue'

import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { TOOLTIP_GEOMETRY } from '@/constants/tooltip'

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

function mountTooltip(text = 'Inspect commit\n0123456789abcdef0123456789abcdef01234567') {
  const clicked = vi.fn()
  const wrapper = mount(GcTooltip, {
    attachTo: document.body,
    props: { text },
    slots: { default: ({ describedBy }: { describedBy: string | undefined }) => h('button', { 'aria-describedby': describedBy, onClick: clicked }, 'Commit') },
  })
  return { wrapper, clicked }
}

function shownTooltip(): HTMLElement {
  const tooltip = document.querySelector<HTMLElement>('[role="tooltip"]')
  if (tooltip === null) throw new Error('Expected a visible tooltip')
  return tooltip
}

describe('GcTooltip', () => {
  it('shows multiline text on hover outside the trigger subtree and does not intercept clicks', async () => {
    const { wrapper, clicked } = mountTooltip()
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
    await wrapper.get('span').trigger('mouseenter')
    await flushPromises()
    const tooltip = shownTooltip()
    expect(tooltip.textContent).toContain('\n0123456789abcdef')
    expect(tooltip.classList.contains('whitespace-pre-line')).toBe(true)
    expect(tooltip.style.overflowWrap).toBe('anywhere')
    expect(wrapper.get('button').attributes('aria-describedby')).toBe(tooltip.id)
    expect(wrapper.get('span').element.contains(tooltip)).toBe(false)
    expect(document.body.contains(tooltip)).toBe(true)
    await wrapper.get('button').trigger('click')
    expect(clicked).toHaveBeenCalledTimes(1)
    await wrapper.get('span').trigger('mouseleave')
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
  })

  it('opens on keyboard focus and Escape dismisses until another deliberate entry', async () => {
    const { wrapper } = mountTooltip()
    await wrapper.get('button').trigger('focusin')
    await flushPromises()
    expect(wrapper.get('button').attributes('aria-describedby')).toBe(shownTooltip().id)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await nextTick()
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
    expect(wrapper.get('button').attributes('aria-describedby')).toBeUndefined()
    await wrapper.get('button').trigger('focusout')
    await wrapper.get('button').trigger('focusin')
    await flushPromises()
    expect(shownTooltip().textContent).toContain('Inspect commit')
  })

  it('keeps tooltip text readable while the pointer crosses the bridge and rests over it', async () => {
    const { wrapper } = mountTooltip()
    await wrapper.get('span').trigger('mouseenter')
    await flushPromises()
    const tooltip = shownTooltip()
    const bridge = tooltip.parentElement
    if (bridge === null) throw new Error('Tooltip must have a hover bridge')
    await wrapper.get('span').trigger('mouseleave', { relatedTarget: bridge })
    expect(document.querySelector('[role="tooltip"]')).toBe(tooltip)
    bridge.dispatchEvent(new MouseEvent('mouseenter'))
    bridge.dispatchEvent(new MouseEvent('mouseleave', { relatedTarget: document.body }))
    await nextTick()
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
  })

  it('clears dismissed tooltip hover state before a subsequent focus cycle', async () => {
    const { wrapper } = mountTooltip()
    await wrapper.get('span').trigger('mouseenter')
    await flushPromises()
    const bridge = shownTooltip().parentElement!
    await wrapper.get('span').trigger('mouseleave', { relatedTarget: bridge })
    bridge.dispatchEvent(new MouseEvent('mouseenter'))
    await nextTick()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await nextTick()
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
    await wrapper.get('button').trigger('focusin')
    await flushPromises()
    expect(shownTooltip().textContent).toContain('Inspect commit')
    await wrapper.get('button').trigger('focusout', { relatedTarget: document.body })
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
  })

  it('clamps at the right edge and flips above a trigger near the viewport bottom', async () => {
    const viewportWidth = 320
    const viewportHeight = 240
    vi.stubGlobal('innerWidth', viewportWidth)
    vi.stubGlobal('innerHeight', viewportHeight)
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return this.getAttribute('role') === 'tooltip'
        ? new DOMRect(0, 0, 260, 60)
        : new DOMRect(290, 210, 25, 20)
    })
    const { wrapper } = mountTooltip()
    await wrapper.get('span').trigger('mouseenter')
    await flushPromises()
    const bridge = shownTooltip().parentElement!
    const left = Number.parseFloat(bridge.style.left)
    const top = Number.parseFloat(bridge.style.top)
    expect(left).toBeGreaterThanOrEqual(TOOLTIP_GEOMETRY.viewportMargin)
    expect(left + 260).toBeLessThanOrEqual(viewportWidth - TOOLTIP_GEOMETRY.viewportMargin)
    expect(top + 60 + TOOLTIP_GEOMETRY.gap).toBeLessThanOrEqual(210)
    expect(bridge.style.maxWidth).toBe(`${viewportWidth - TOOLTIP_GEOMETRY.viewportMargin * 2}px`)
    expect(bridge.style.visibility).toBe('visible')
  })

  it('allows scrolling its text, dismisses on outside scroll, and removes global listeners on unmount', async () => {
    const documentRemoval = vi.spyOn(document, 'removeEventListener')
    const windowRemoval = vi.spyOn(window, 'removeEventListener')
    const { wrapper } = mountTooltip()
    await wrapper.get('button').trigger('focusin')
    await flushPromises()
    shownTooltip().dispatchEvent(new Event('scroll', { bubbles: true }))
    await nextTick()
    expect(document.querySelector('[role="tooltip"]')).not.toBeNull()
    document.dispatchEvent(new Event('scroll'))
    await nextTick()
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
    await wrapper.get('button').trigger('focusout')
    await wrapper.get('button').trigger('focusin')
    await flushPromises()
    expect(document.querySelectorAll('[role="tooltip"]').length).toBeGreaterThan(0)
    wrapper.unmount()
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
    expect(documentRemoval).toHaveBeenCalledWith('keydown', expect.any(Function))
    expect(documentRemoval).toHaveBeenCalledWith('scroll', expect.any(Function), true)
    expect(windowRemoval).toHaveBeenCalledWith('resize', expect.any(Function))
  })

  it('does not expose an empty tooltip or a dangling description', async () => {
    const { wrapper } = mountTooltip('  ')
    await wrapper.get('button').trigger('focusin')
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
    expect(wrapper.get('button').attributes('aria-describedby')).toBeUndefined()
  })
})
