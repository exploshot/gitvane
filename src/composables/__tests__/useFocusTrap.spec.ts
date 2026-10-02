import { describe, expect, it } from 'vitest'

import { focusableWithin, trapTab } from '@/composables/useFocusTrap'

function mount(html: string): HTMLElement {
  const root = document.createElement('section')
  root.tabIndex = -1
  root.innerHTML = html
  document.body.append(root)
  return root
}

function tab(shift = false): KeyboardEvent {
  return new KeyboardEvent('keydown', { key: 'Tab', shiftKey: shift, cancelable: true })
}

describe('focusableWithin', () => {
  it('finds every enabled control without relying on offsetParent', () => {
    const root = mount('<button id="a"></button><input id="b"><a id="c" href="#"></a>')

    expect(focusableWithin(root).map(element => element.id)).toEqual(['a', 'b', 'c'])
    expect(root.querySelector<HTMLElement>('#a')?.offsetParent).toBeNull()
  })

  it('skips disabled, tabindex -1, hidden and display-none controls', () => {
    const root = mount([
      '<button id="a"></button>',
      '<button id="disabled" disabled></button>',
      '<div id="untabbable" tabindex="-1"></div>',
      '<button id="hidden" hidden></button>',
      '<button id="none" style="display: none"></button>',
      '<button id="invisible" style="visibility: hidden"></button>',
      '<div hidden><button id="nested"></button></div>',
      '<div aria-hidden="true"><button id="aria"></button></div>',
      '<button id="z"></button>',
    ].join(''))

    expect(focusableWithin(root).map(element => element.id)).toEqual(['a', 'z'])
  })

  it('skips controls inside CSS-hidden ancestors', () => {
    const root = mount([
      '<button id="visible"></button>',
      '<div style="display: none"><button id="nested"></button></div>',
      '<button id="last"></button>',
    ].join(''))

    expect(root.querySelectorAll('button').length).toBeGreaterThanOrEqual(3)
    expect(focusableWithin(root).map(element => element.id)).toEqual(['visible', 'last'])
  })

  it('returns nothing for a missing container', () => {
    expect(focusableWithin(null)).toEqual([])
  })
})

describe('trapTab', () => {
  it('wraps forward from the last control to the first', () => {
    const root = mount('<button id="a"></button><button id="b"></button>')
    root.querySelector<HTMLElement>('#b')?.focus()
    const event = tab()

    trapTab(root, event)

    expect(document.activeElement?.id).toBe('a')
    expect(event.defaultPrevented).toBe(true)
  })

  it('wraps backward from the first control to the last', () => {
    const root = mount('<button id="a"></button><button id="b"></button>')
    root.querySelector<HTMLElement>('#a')?.focus()
    const event = tab(true)

    trapTab(root, event)

    expect(document.activeElement?.id).toBe('b')
    expect(event.defaultPrevented).toBe(true)
  })

  it('leaves an interior Tab to the browser', () => {
    const root = mount('<button id="a"></button><button id="b"></button><button id="c"></button>')
    root.querySelector<HTMLElement>('#b')?.focus()
    const event = tab()

    trapTab(root, event)

    expect(document.activeElement?.id).toBe('b')
    expect(event.defaultPrevented).toBe(false)
  })

  it('wraps past a hidden trailing control rather than escaping the trap', () => {
    const root = mount('<button id="a"></button><button id="b"></button><button id="hidden" hidden></button>')
    root.querySelector<HTMLElement>('#b')?.focus()
    const event = tab()

    trapTab(root, event)

    expect(document.activeElement?.id).toBe('a')
  })

  it('holds focus on the container when nothing inside is focusable', () => {
    const root = mount('<p>empty</p>')
    const event = tab()

    trapTab(root, event)

    expect(document.activeElement).toBe(root)
    expect(event.defaultPrevented).toBe(true)
  })

  it('ignores keys other than Tab', () => {
    const root = mount('<button id="a"></button>')
    const event = new KeyboardEvent('keydown', { key: 'ArrowDown', cancelable: true })

    trapTab(root, event)

    expect(event.defaultPrevented).toBe(false)
  })
})
