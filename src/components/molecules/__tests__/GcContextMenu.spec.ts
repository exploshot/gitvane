import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcContextMenu from '@/components/molecules/GcContextMenu.vue'
import {
  CONTEXT_MENU_COPY, CONTEXT_MENU_GEOMETRY, CONTEXT_MENU_KEYS,
  disabledItem, menuItem, menuSeparator, withoutEmptySeparatorGroups,
} from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'

const { labels, unavailable } = CONTEXT_MENU_COPY

const actions: ContextMenuAction[] = [
  menuItem('inspect', labels.openDiff),
  menuItem('copy-path', labels.copyFilePath),
  menuSeparator('separator-files'),
  menuItem('finder', labels.showInFinder),
  disabledItem('stash', labels.stashFile, unavailable.fileStash),
]
const COMMAND_COUNT = actions.filter((action) => action.kind === 'command').length
const ITEM_COUNT = actions.filter((action) => action.kind !== 'separator').length
const MEASURED_WIDTH = 320
const MEASURED_HEIGHT = 200

enableAutoUnmount(afterEach)
afterEach(() => vi.restoreAllMocks())

function mountMenu(onClose?: () => void) {
  const wrapper = mount(GcContextMenu, {
    attachTo: document.body,
    props: { actions },
    attrs: onClose === undefined ? {} : { onClose },
    slots: { default: '<button type="button" data-invoker>Row</button>' },
    global: { stubs: { teleport: true } },
  })
  return wrapper
}

async function open(wrapper: ReturnType<typeof mountMenu>, x = 40, y = 40) {
  const invoker = wrapper.get('[data-invoker]')
  const element = invoker.element
  if (element instanceof HTMLElement) element.focus()
  await invoker.trigger('contextmenu', { clientX: x, clientY: y })
  await nextTick()
  return invoker.element
}

function commands(wrapper: ReturnType<typeof mountMenu>) {
  return wrapper.findAll('[role="menuitem"]:not([aria-disabled="true"])')
}

function menuItems(wrapper: ReturnType<typeof mountMenu>) {
  return wrapper.findAll('[role="menuitem"]')
}

function press(key: string): void {
  document.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }))
}

function measure(width: number, height: number): () => void {
  const widthDescriptor = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetWidth')
  const heightDescriptor = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetHeight')
  Object.defineProperty(HTMLElement.prototype, 'offsetWidth', { configurable: true, get: () => width })
  Object.defineProperty(HTMLElement.prototype, 'offsetHeight', { configurable: true, get: () => height })
  return () => {
    if (widthDescriptor !== undefined) Object.defineProperty(HTMLElement.prototype, 'offsetWidth', widthDescriptor)
    if (heightDescriptor !== undefined) Object.defineProperty(HTMLElement.prototype, 'offsetHeight', heightDescriptor)
  }
}

describe('GcContextMenu', () => {
  it('opens on right-click, renders every action and focuses the first command', async () => {
    const wrapper = mountMenu()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
    const invoker = await open(wrapper)
    const panel = wrapper.get('[data-ui="context-menu"]')
    expect(panel.classes()).toContain('gc-surface--menu')
    expect(panel.classes()).toContain('shadow-lg')
    expect(panel.attributes('aria-label')).toBe(CONTEXT_MENU_COPY.label)
    expect(ITEM_COUNT).toBeGreaterThan(0)
    expect(wrapper.findAll('[role="menuitem"]')).toHaveLength(ITEM_COUNT)
    expect(wrapper.findAll('[role="separator"]')).toHaveLength(actions.length - ITEM_COUNT)
    const items = commands(wrapper)
    expect(items).toHaveLength(COMMAND_COUNT)
    expect(items[0].text()).toBe(labels.openDiff)
    expect(document.activeElement).toBe(items[0].element)
    expect(document.activeElement).not.toBe(invoker)
    expect(wrapper.emitted('open')).toEqual([[]])
  })

  it('NGG-1659 names the menu after its target when a label is given', async () => {
    const wrapper = mount(GcContextMenu, {
      attachTo: document.body,
      props: { actions, label: 'feature/login' },
      slots: { default: '<button type="button" data-invoker>Row</button>' },
      global: { stubs: { teleport: true } },
    })
    await open(wrapper)
    expect(wrapper.get('[data-ui="context-menu"]').attributes('aria-label')).toBe(CONTEXT_MENU_COPY.labelFor('feature/login'))
    expect(CONTEXT_MENU_COPY.labelFor('feature/login')).not.toBe(CONTEXT_MENU_COPY.label)
  })

  it('NGG-1659 keeps disabled items keyboard-focusable and describes them with their reason', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    press(CONTEXT_MENU_KEYS.last)
    const focused = document.activeElement
    const disabled = wrapper.get('[role="menuitem"][aria-disabled="true"]')
    expect(focused).toBe(disabled.element)
    expect(disabled.attributes('disabled')).toBeUndefined()
    const describedBy = disabled.attributes('aria-describedby')
    expect(describedBy).toBeTruthy()
    expect(document.getElementById(describedBy ?? '')?.textContent).toBe(unavailable.fileStash)
  })

  it('NGG-1659 does not swallow the native menu when only separators remain', async () => {
    const wrapper = mount(GcContextMenu, {
      attachTo: document.body,
      props: { actions: [menuSeparator('a'), menuSeparator('b')] },
      slots: { default: '<button type="button" data-invoker>Row</button>' },
      global: { stubs: { teleport: true } },
    })
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 5, clientY: 5 })
    wrapper.get('[data-invoker]').element.dispatchEvent(event)
    await nextTick()
    expect(event.defaultPrevented).toBe(false)
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
    const mousedown = new MouseEvent('mousedown', { bubbles: true, cancelable: true, button: 2 })
    wrapper.get('[data-invoker]').element.dispatchEvent(mousedown)
    expect(mousedown.defaultPrevented).toBe(false)
  })

  it('emits close only after an open menu closes', async () => {
    const wrapper = mountMenu()
    expect(wrapper.emitted('close')).toBeUndefined()
    await open(wrapper)
    press(CONTEXT_MENU_KEYS.dismiss)
    await nextTick()
    expect(wrapper.emitted('close')).toEqual([[]])
  })

  it('moves roving focus with the arrow, Home and End keys and wraps at both ends', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    const items = menuItems(wrapper)
    expect(items).toHaveLength(ITEM_COUNT)
    expect(items.length).toBeGreaterThan(2)
    press(CONTEXT_MENU_KEYS.next)
    expect(document.activeElement).toBe(items[1].element)
    press(CONTEXT_MENU_KEYS.previous)
    expect(document.activeElement).toBe(items[0].element)
    press(CONTEXT_MENU_KEYS.previous)
    expect(document.activeElement).toBe(items[items.length - 1].element)
    press(CONTEXT_MENU_KEYS.next)
    expect(document.activeElement).toBe(items[0].element)
    press(CONTEXT_MENU_KEYS.last)
    expect(document.activeElement).toBe(items[items.length - 1].element)
    press(CONTEXT_MENU_KEYS.first)
    expect(document.activeElement).toBe(items[0].element)
  })

  it('closes on Escape and returns focus to the invoker', async () => {
    let focusedAtClose: Element | null = null
    const wrapper = mountMenu(() => { focusedAtClose = document.activeElement })
    const invoker = await open(wrapper)
    const focusedItem = commands(wrapper)[0].element
    expect(commands(wrapper).length).toBeGreaterThan(0)
    press(CONTEXT_MENU_KEYS.dismiss)
    expect(focusedAtClose).toBe(focusedItem)
    await nextTick()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
    expect(document.activeElement).toBe(invoker)
  })

  it('closes on an outside pointer press and returns focus to the invoker', async () => {
    const wrapper = mountMenu()
    const invoker = await open(wrapper)
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    await nextTick()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
    expect(document.activeElement).toBe(invoker)
  })

  it('returns focus to a row without a native focus target after an action', async () => {
    const wrapper = mount(GcContextMenu, {
      attachTo: document.body,
      props: { actions },
      slots: { default: '<span data-row-content>Row</span>' },
      global: { stubs: { teleport: true } },
    })
    const row = wrapper.element
    expect(row).toBeInstanceOf(HTMLElement)
    await wrapper.get('[data-row-content]').trigger('contextmenu', { clientX: 10, clientY: 10 })
    await nextTick()
    const item = wrapper.get('[role="menuitem"]:not([aria-disabled="true"])')
    expect(document.activeElement).toBe(item.element)
    await item.trigger('click')
    expect(wrapper.emitted('select')).toEqual([['inspect']])
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
    expect(document.activeElement).toBe(row)
  })

  it('stays open when scrolling outside the panel leaves the anchor unchanged', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    const panel = wrapper.get('[data-ui="context-menu"]')
    expect(commands(wrapper).length).toBeGreaterThan(0)
    panel.element.dispatchEvent(new Event('scroll', { bubbles: true }))
    await nextTick()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(true)
    document.body.dispatchEvent(new Event('scroll'))
    await nextTick()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(true)
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('closes when scrolling moves the anchor', async () => {
    const wrapper = mountMenu()
    const invoker = await open(wrapper)
    if (!(invoker instanceof HTMLElement)) throw new Error('invoker is not an element')
    const rect = invoker.getBoundingClientRect()
    vi.spyOn(invoker, 'getBoundingClientRect').mockReturnValue(new DOMRect(
      rect.left + CONTEXT_MENU_GEOMETRY.viewportMargin, rect.top,
    ))
    document.body.dispatchEvent(new Event('scroll'))
    await nextTick()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
    expect(wrapper.emitted('close')).toEqual([[]])
  })

  it.each(['width', 'height'] as const)('closes when scrolling changes the anchor %s', async (dimension) => {
    const wrapper = mountMenu()
    const invoker = await open(wrapper)
    if (!(invoker instanceof HTMLElement)) throw new Error('invoker is not an element')
    const rect = invoker.getBoundingClientRect()
    const delta = CONTEXT_MENU_GEOMETRY.viewportMargin
    const changed = {
      left: rect.left,
      top: rect.top,
      right: rect.right + (dimension === 'width' ? delta : 0),
      bottom: rect.bottom + (dimension === 'height' ? delta : 0),
    } as DOMRect
    expect(changed.left).toBe(rect.left)
    expect(changed.top).toBe(rect.top)
    expect(changed[dimension === 'width' ? 'right' : 'bottom'])
      .not.toBe(rect[dimension === 'width' ? 'right' : 'bottom'])
    vi.spyOn(invoker, 'getBoundingClientRect').mockReturnValue(changed)
    expect(invoker.isConnected).toBe(true)
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(true)
    document.body.dispatchEvent(new Event('scroll'))
    await nextTick()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
    expect(wrapper.emitted('close')).toEqual([[]])
  })

  it('closes when scrolling finds the anchor detached', async () => {
    const wrapper = mountMenu()
    const invoker = await open(wrapper)
    invoker.remove()
    document.body.dispatchEvent(new Event('scroll'))
    await nextTick()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
  })

  it('closes when the viewport resizes', async () => {
    const wrapper = mountMenu()
    await open(wrapper)
    expect(commands(wrapper).length).toBeGreaterThan(0)
    window.dispatchEvent(new Event('resize'))
    await nextTick()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
  })

  it('clamps to the viewport from the measured panel box rather than the estimated width', async () => {
    const restore = measure(MEASURED_WIDTH, MEASURED_HEIGHT)
    try {
      const margin = CONTEXT_MENU_GEOMETRY.viewportMargin
      const requestedX = window.innerWidth - margin
      const requestedY = window.innerHeight - margin
      const measuredLeft = window.innerWidth - MEASURED_WIDTH - margin
      const measuredTop = window.innerHeight - MEASURED_HEIGHT - margin
      const estimatedLeft = window.innerWidth - CONTEXT_MENU_GEOMETRY.panelWidth - margin
      const estimatedTop = window.innerHeight - actions.length * CONTEXT_MENU_GEOMETRY.estimatedItemHeight - margin
      expect(measuredLeft).not.toBe(estimatedLeft)
      expect(measuredTop).not.toBe(estimatedTop)
      const wrapper = mountMenu()
      await open(wrapper, requestedX, requestedY)
      const style = wrapper.get('[data-ui="context-menu"]').attributes('style')
      expect(style).toContain(`left: ${measuredLeft}px`)
      expect(style).toContain(`top: ${measuredTop}px`)
    } finally {
      restore()
    }
  })

  it('emits the chosen command and leaves disabled items inert', async () => {
    const wrapper = mountMenu()
    const invoker = await open(wrapper)
    const disabled = wrapper.findAll('[role="menuitem"][aria-disabled="true"]')
    expect(disabled).toHaveLength(ITEM_COUNT - COMMAND_COUNT)
    expect(disabled[0].text()).toBe(labels.stashFile)
    await disabled[0].trigger('click')
    expect(wrapper.emitted('select')).toBeUndefined()
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(true)
    const items = commands(wrapper)
    expect(items.length).toBeGreaterThan(1)
    await items[1].trigger('click')
    expect(wrapper.emitted('select')).toEqual([['copy-path']])
    expect(wrapper.find('[data-ui="context-menu"]').exists()).toBe(false)
    expect(document.activeElement).toBe(invoker)
  })
})

describe('empty separator groups', () => {
  it('drops leading, trailing and adjacent separators and keeps a single separator between groups', () => {
    const first = menuItem('first', labels.openDiff)
    const second = menuItem('second', labels.copyFilePath)
    const input: ContextMenuAction[] = [
      menuSeparator('lead'), first, menuSeparator('a'), menuSeparator('b'), second, menuSeparator('tail'),
    ]
    const output = withoutEmptySeparatorGroups(input)
    expect(output.map((action) => action.id)).toEqual(['first', 'a', 'second'])
    expect(withoutEmptySeparatorGroups([menuSeparator('only')])).toEqual([])
  })

  it('renders no adjacent separators', async () => {
    const wrapper = mount(GcContextMenu, {
      attachTo: document.body,
      props: { actions: [menuItem('a', labels.openDiff), menuSeparator('x'), menuSeparator('y'), menuItem('b', labels.copyFilePath)] },
      slots: { default: '<button type="button" data-invoker>Row</button>' },
      global: { stubs: { teleport: true } },
    })
    await wrapper.get('[data-invoker]').trigger('contextmenu', { clientX: 10, clientY: 10 })
    await nextTick()
    expect(wrapper.findAll('[role="menuitem"]')).toHaveLength(2)
    expect(wrapper.findAll('[role="separator"]')).toHaveLength(1)
  })
})
