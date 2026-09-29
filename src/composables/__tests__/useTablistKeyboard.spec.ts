import { afterEach, describe, expect, it } from 'vitest'

import { onManualTablistKeydown, onTablistKeydown } from '@/composables/useTablistKeyboard'

const TAB_COUNT = 3

function tablist(handler: (event: KeyboardEvent) => void) {
  const list = document.createElement('div')
  list.setAttribute('role', 'tablist')
  const clicks: number[] = []
  const tabs = Array.from({ length: TAB_COUNT }, (_, index) => {
    const tab = document.createElement('button')
    tab.setAttribute('role', 'tab')
    tab.addEventListener('click', () => clicks.push(index))
    list.append(tab)
    return tab
  })
  list.addEventListener('keydown', handler)
  document.body.append(list)
  return { list, tabs, clicks }
}

function press(target: HTMLElement, key: string): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
  target.dispatchEvent(event)
  return event
}

afterEach(() => { document.body.replaceChildren() })

describe('tablist keyboard', () => {
  it('activates the tab it moves to in automatic mode', () => {
    const { tabs, clicks } = tablist(onTablistKeydown)
    expect(tabs).toHaveLength(TAB_COUNT)
    tabs[0]!.focus()
    expect(press(tabs[0]!, 'ArrowRight').defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(tabs[1])
    press(tabs[1]!, 'End')
    expect(document.activeElement).toBe(tabs[TAB_COUNT - 1])
    expect(clicks).toEqual([1, TAB_COUNT - 1])
  })

  it('only moves focus in manual mode and activates on Enter', () => {
    const { tabs, clicks } = tablist(onManualTablistKeydown)
    expect(tabs).toHaveLength(TAB_COUNT)
    tabs[0]!.focus()
    press(tabs[0]!, 'ArrowLeft')
    expect(document.activeElement).toBe(tabs[TAB_COUNT - 1])
    press(tabs[TAB_COUNT - 1]!, 'Home')
    expect(document.activeElement).toBe(tabs[0])
    expect(clicks).toEqual([])
    expect(press(tabs[0]!, 'Enter').defaultPrevented).toBe(true)
    expect(clicks).toEqual([0])
  })

  it('skips disabled tabs and ignores other keys in both modes', () => {
    const handlers = [onTablistKeydown, onManualTablistKeydown]
    expect(handlers).toHaveLength(2)
    for (const handler of handlers) {
      const { tabs, clicks } = tablist(handler)
      tabs[1]!.disabled = true
      tabs[0]!.focus()
      press(tabs[0]!, 'ArrowRight')
      expect(document.activeElement).toBe(tabs[2])
      const ignored = press(tabs[2]!, 'a')
      expect(ignored.defaultPrevented).toBe(false)
      expect(clicks.every(index => index !== 1)).toBe(true)
      document.body.replaceChildren()
    }
  })
})
