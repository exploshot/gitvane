import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import { CONTEXT_MENU_KEYS } from '@/constants/contextMenu'

const LABEL = 'More ways to add a repository'
const TRIGGER_SELECTOR = '[data-ui="menu-button.trigger"]'
const PANEL_SELECTOR = '[data-ui="menu-button.panel"]'
const ITEM_SELECTOR = '[data-item]'

enableAutoUnmount(afterEach)

function mountMenu(disabled = false) {
  return mount(GcMenuButton, {
    attachTo: document.body,
    props: { label: LABEL, disabled },
    slots: {
      default: '<span>Trigger</span>',
      panel: `
        <button type="button" data-item>One</button>
        <button type="button" data-item disabled>Two</button>
        <button type="button" data-item>Three</button>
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

// see NGG-244: the panel is teleported to document.body, outside VTU's
// find/get/findAll subtree - query and drive it through the real document.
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

  it('closes on an outside pointerdown', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    await nextTick()
    expect(wrapper.find(PANEL_SELECTOR).exists()).toBe(false)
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

  // see NGG-244: the panel used to render inside its `relative inline-flex`
  // trigger wrapper, so an ancestor with overflow-hidden (eg the topbar's
  // repo-source.group) clipped it. Teleporting to document.body means the
  // rendered ancestor chain, walked at runtime, has nothing between the
  // panel and the body no app-authored ancestor can clip it.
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
