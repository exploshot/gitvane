import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import { CONTEXT_MENU_GEOMETRY, CONTEXT_MENU_KEYS } from '@/constants/contextMenu'

const LABEL = 'More ways to add a repository'
const TRIGGER_SELECTOR = '[data-ui="menu-button.trigger"]'
const PANEL_SELECTOR = '[data-ui="menu-button.panel"]'
const ITEM_SELECTOR = '[data-item]'
const VIEWPORT_WIDTH = 420
const VIEWPORT_HEIGHT = 320
const PANEL_WIDTH = 300
const PANEL_HEIGHT = 220
const SCROLLED_TRIGGER_TOP = -40

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

function mountMenu(disabled = false, align: 'start' | 'end' = 'end', appearance: 'default' | 'command' = 'default') {
  return mount(GcMenuButton, {
    attachTo: document.body,
    props: { label: LABEL, disabled, align, appearance },
    slots: {
      default: '<span>Trigger</span>',
      panel: `
        <button type="button" role="menuitem" data-item>One</button>
        <button type="button" role="menuitem" data-item disabled>Two</button>
        <div role="separator"></div>
        <button type="button" role="menuitem" data-destructive data-item>Three</button>
      `,
    },
  })
}

async function open(wrapper: ReturnType<typeof mountMenu>) {
  const trigger = wrapper.get(TRIGGER_SELECTOR)
  await trigger.trigger('click')
  await nextTick()
  return trigger.element
}

function panelElement(): HTMLElement | null {
  return document.querySelector<HTMLElement>(PANEL_SELECTOR)
}

function items(): HTMLElement[] {
  return [...document.querySelectorAll<HTMLElement>(`${ITEM_SELECTOR}:not(:disabled)`)]
}

function press(key: string): void {
  document.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }))
}

function click(element: HTMLElement): void {
  element.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }))
}

describe('GcMenuButton', () => {
  it.each(['default', 'command'] as const)('uses the shared menu surface for %s appearance', async appearance => {
    const wrapper = mountMenu(false, 'end', appearance)
    await open(wrapper)
    const panel = panelElement()
    if (panel === null) throw new Error('panel is not rendered')
    expect(panel.classList.contains('gc-surface--menu')).toBe(true)
    expect(panel.classList.contains('shadow-lg')).toBe(true)
    const menuItems = panel.querySelectorAll('[role="menuitem"]')
    expect(menuItems.length).toBeGreaterThan(0)
    expect(menuItems).toHaveLength(panel.querySelectorAll(ITEM_SELECTOR).length)
    expect(panel.querySelector('[role="menuitem"]:disabled')).not.toBeNull()
    expect(panel.querySelector('[role="menuitem"][data-destructive]')).not.toBeNull()
    expect(panel.querySelector('[role="separator"]')).not.toBeNull()
    if (appearance === 'command') expect(wrapper.get(TRIGGER_SELECTOR).classes()).toContain('gc-menu-button-trigger--command')
  })

  it('keeps non-list panel content inside the shared surface', async () => {
    const wrapper = mount(GcMenuButton, {
      attachTo: document.body,
      props: { label: LABEL },
      slots: {
        default: '<span>Trigger</span>',
        panel: '<div data-account-card><strong>Account</strong><input data-account-input /></div>',
      },
    })
    await wrapper.get(TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    const panel = panelElement()
    if (panel === null) throw new Error('panel is not rendered')
    expect(panel.classList.contains('gc-surface--menu')).toBe(true)
    expect(panel.querySelector('[data-account-card] [data-account-input]')).not.toBeNull()
  })

  it.each([
    { align: 'start' as const, anchorLeft: 380, anchorRight: 400, expectedLeft: VIEWPORT_WIDTH - PANEL_WIDTH - CONTEXT_MENU_GEOMETRY.viewportMargin },
    { align: 'end' as const, anchorLeft: 4, anchorRight: 24, expectedLeft: CONTEXT_MENU_GEOMETRY.viewportMargin },
  ])('keeps a wide $align menu inside the viewport near an edge', async ({ align, anchorLeft, anchorRight, expectedLeft }) => {
    vi.stubGlobal('innerWidth', VIEWPORT_WIDTH)
    vi.stubGlobal('innerHeight', VIEWPORT_HEIGHT)
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
      left: anchorLeft, right: anchorRight, top: 270, bottom: 290,
      width: anchorRight - anchorLeft, height: 20, x: anchorLeft, y: 270, toJSON() {},
    })
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(PANEL_WIDTH)
    vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(PANEL_HEIGHT)
    const wrapper = mountMenu(false, align)
    await open(wrapper)
    const panel = panelElement()
    if (panel === null) throw new Error('panel is not rendered')
    expect(Number.parseFloat(panel.style.left)).toBe(expectedLeft)
    expect(Number.parseFloat(panel.style.top)).toBe(VIEWPORT_HEIGHT - PANEL_HEIGHT - CONTEXT_MENU_GEOMETRY.viewportMargin)
    expect(Number.parseFloat(panel.style.left) + PANEL_WIDTH).toBeLessThanOrEqual(VIEWPORT_WIDTH - CONTEXT_MENU_GEOMETRY.viewportMargin)
    expect(Number.parseFloat(panel.style.top) + PANEL_HEIGHT).toBeLessThanOrEqual(VIEWPORT_HEIGHT - CONTEXT_MENU_GEOMETRY.viewportMargin)
    expect(panel.style.maxWidth).toContain('100vw')
    expect(panel.style.maxHeight).toContain('100vh')
  })

  it('opens on click, exposes menu semantics and focuses the first enabled item', async () => {
    const wrapper = mountMenu()
    const trigger = wrapper.get(TRIGGER_SELECTOR)
    expect(trigger.attributes('aria-haspopup')).toBe('menu')
    expect(trigger.attributes('aria-expanded')).toBe('false')
    expect(wrapper.find(PANEL_SELECTOR).exists()).toBe(false)
    const invoker = await open(wrapper)
    expect(trigger.attributes('aria-expanded')).toBe('true')
    const panel = panelElement()
    if (panel === null) throw new Error('panel is not rendered')
    expect(panel.getAttribute('role')).toBe('menu')
    expect(panel.getAttribute('aria-label')).toBe(LABEL)
    const enabled = items()
    expect(enabled.length).toBeGreaterThan(1)
    expect(document.activeElement).toBe(enabled[0])
    expect(document.activeElement).not.toBe(invoker)
  })

  it('moves roving focus with arrow, Home and End keys, skips disabled items and wraps at both ends', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    const enabled = items()
    expect(enabled).toHaveLength(2)
    press(CONTEXT_MENU_KEYS.next)
    expect(document.activeElement).toBe(enabled[1])
    press(CONTEXT_MENU_KEYS.next)
    expect(document.activeElement).toBe(enabled[0])
    press(CONTEXT_MENU_KEYS.previous)
    expect(document.activeElement).toBe(enabled[1])
    press(CONTEXT_MENU_KEYS.first)
    expect(document.activeElement).toBe(enabled[0])
    press(CONTEXT_MENU_KEYS.last)
    expect(document.activeElement).toBe(enabled[1])
  })

  it('closes on Escape and returns focus to the trigger', async () => {
    const wrapper = mountMenu()
    const invoker = await open(wrapper)
    press(CONTEXT_MENU_KEYS.dismiss)
    await nextTick()
    expect(wrapper.find(PANEL_SELECTOR).exists()).toBe(false)
    expect(document.activeElement).toBe(invoker)
  })

  it('closes when the viewport resizes', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    window.dispatchEvent(new Event('resize'))
    await nextTick()
    expect(wrapper.find(PANEL_SELECTOR).exists()).toBe(false)
  })

  it('keeps a height-limited panel open while it scrolls so lower actions remain reachable', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    const panel = panelElement()
    if (panel === null) throw new Error('panel is not rendered')
    expect(panel.style.maxHeight).toContain('100vh')
    panel.scrollTop = PANEL_HEIGHT
    panel.dispatchEvent(new Event('scroll'))
    await nextTick()
    expect(panelElement()).toBe(panel)
    const enabled = items()
    expect(enabled).toHaveLength(2)
    click(enabled[1])
    await nextTick()
    expect(panelElement()).toBeNull()
  })

  it('stays open when a scroll outside the panel leaves the trigger in place', async () => {
    const wrapper = mountMenu()
    const invoker = await open(wrapper)
    const container = invoker.parentElement
    if (container === null) throw new Error('trigger has no container')
    container.dispatchEvent(new Event('scroll'))
    document.dispatchEvent(new Event('scroll'))
    await nextTick()
    expect(panelElement()).not.toBeNull()
    expect(invoker.getAttribute('aria-expanded')).toBe('true')
  })

  it('closes when a scroll moves the trigger away from where the panel was anchored', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    expect(panelElement()).not.toBeNull()
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
      left: 0, right: 20, top: SCROLLED_TRIGGER_TOP, bottom: SCROLLED_TRIGGER_TOP + 20,
      width: 20, height: 20, x: 0, y: SCROLLED_TRIGGER_TOP, toJSON() {},
    })
    document.dispatchEvent(new Event('scroll'))
    await nextTick()
    expect(panelElement()).toBeNull()
  })

  it('closes on an outside pointerdown', async () => {
    const wrapper = mountMenu()
    const trigger = await open(wrapper)
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    await nextTick()
    expect(wrapper.find(PANEL_SELECTOR).exists()).toBe(false)
    expect(document.activeElement).toBe(trigger)
  })

  it('opens on ArrowDown from the trigger and focuses the first item', async () => {
    const wrapper = mountMenu()
    const trigger = wrapper.get(TRIGGER_SELECTOR)
    await trigger.trigger('keydown', { key: CONTEXT_MENU_KEYS.next })
    await nextTick()
    expect(panelElement()).not.toBeNull()
    expect(document.activeElement).toBe(items()[0])
  })

  it('closes when an enabled item is clicked but leaves disabled items inert', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    const disabled = document.querySelector<HTMLElement>(`${ITEM_SELECTOR}[disabled]`)
    if (disabled === null) throw new Error('disabled item is not rendered')
    click(disabled)
    await nextTick()
    expect(panelElement()).not.toBeNull()
    const enabled = items()
    click(enabled[0])
    await nextTick()
    expect(wrapper.find(PANEL_SELECTOR).exists()).toBe(false)
  })

  it('never opens while the trigger itself is disabled', async () => {
    const wrapper = mountMenu(true)
    const trigger = wrapper.get(TRIGGER_SELECTOR)
    expect(trigger.attributes('disabled')).toBeDefined()
    await trigger.trigger('click')
    await nextTick()
    expect(wrapper.find(PANEL_SELECTOR).exists()).toBe(false)
  })

  it('teleports the panel straight to the document body, escaping every ancestor that could clip it', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    const panel = document.querySelector<HTMLElement>(PANEL_SELECTOR)
    if (panel === null) throw new Error('panel is not rendered')
    const ancestors: HTMLElement[] = []
    for (let node = panel.parentElement; node !== null; node = node.parentElement) ancestors.push(node)
    expect(ancestors.length).toBeGreaterThan(0)
    expect(ancestors).toContain(document.body)
    const beforeBody = ancestors.slice(0, ancestors.indexOf(document.body))
    expect(beforeBody).toEqual([])
    for (const ancestor of ancestors) expect(ancestor.classList.contains('overflow-hidden')).toBe(false)
    expect(panel.parentElement).toBe(document.body)
  })
})
