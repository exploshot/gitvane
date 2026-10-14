import { mount } from '@vue/test-utils'
import { defineComponent, h, nextTick, ref } from 'vue'
import { describe, expect, it, vi } from 'vitest'

import { statusPanelPosition, useStatusPanelPopover } from '@/composables/useStatusPanelPopover'
import { CONTEXT_MENU_GEOMETRY } from '@/constants/contextMenu'

function mountPopover() {
  const anchor = document.createElement('button')
  const panel = document.createElement('section')
  anchor.textContent = 'trigger'
  panel.tabIndex = -1
  panel.innerHTML = '<button>first</button><button>last</button>'
  document.body.append(anchor, panel)
  const onOpen = vi.fn()
  const onClose = vi.fn()
  let popover!: ReturnType<typeof useStatusPanelPopover>
  const wrapper = mount(defineComponent({
    setup() {
      const trigger = ref({ focus: () => anchor.focus(), getElement: () => anchor })
      popover = useStatusPanelPopover(trigger, { onOpen, onClose })
      popover.setPanel(panel)
      return () => h('div')
    },
  }), { attachTo: document.body })
  return { anchor, onClose, onOpen, panel, popover, wrapper }
}

describe('statusPanelPosition', () => {
  it('preserves the original bottom offset and fits a top-edge panel', () => {
    const anchor = document.createElement('button')
    const panel = document.createElement('section')
    Object.defineProperty(panel, 'offsetWidth', { value: 240 })
    vi.spyOn(anchor, 'getBoundingClientRect').mockReturnValue({
      left: 900, top: 0, bottom: 24,
    } as DOMRect)

    expect(statusPanelPosition(anchor, panel, { width: 1024, height: 768 })).toEqual({
      bottom: 772,
      top: 28,
      maxHeight: 728,
      left: 1024 - 240 - CONTEXT_MENU_GEOMETRY.viewportMargin,
    })
  })

  it('limits a panel taller than the viewport to the space above its anchor', () => {
    const anchor = document.createElement('button')
    const panel = document.createElement('section')
    Object.defineProperty(panel, 'offsetWidth', { value: 240 })
    Object.defineProperty(panel, 'offsetHeight', { value: 900 })
    vi.spyOn(anchor, 'getBoundingClientRect').mockReturnValue({
      left: 20, top: 480,
    } as DOMRect)

    const { maxHeight } = statusPanelPosition(anchor, panel, { width: 1024, height: 768 })

    expect(maxHeight).toBe(464)
    expect(maxHeight).toBeLessThan(panel.offsetHeight)
  })

  it('keeps a tall panel visible when its anchor is near the top edge', () => {
    const anchor = document.createElement('button')
    const panel = document.createElement('section')
    Object.defineProperty(panel, 'offsetHeight', { value: 900 })
    vi.spyOn(anchor, 'getBoundingClientRect').mockReturnValue({
      left: 20, top: 8, bottom: 32,
    } as DOMRect)

    const position = statusPanelPosition(anchor, panel, { width: 1024, height: 768 })

    expect(position.bottom).toBe(764)
    expect(position.top).toBe(36)
    expect(position.maxHeight).toBeGreaterThan(0)
    expect(position.maxHeight).toBeLessThan(panel.offsetHeight)
    expect(position.top === null ? Infinity : position.top + position.maxHeight)
      .toBeLessThanOrEqual(768 - CONTEXT_MENU_GEOMETRY.viewportMargin)
  })
})

describe('useStatusPanelPopover', () => {
  it('focuses on open and closes when the viewport resizes', async () => {
    const { anchor, onClose, onOpen, panel, popover, wrapper } = mountPopover()
    await popover.show()

    expect(onOpen).toHaveBeenCalledTimes(1)
    expect(document.activeElement).toBe(panel)
    const last = panel.querySelector<HTMLButtonElement>('button:last-child')
    const first = panel.querySelector<HTMLButtonElement>('button:first-child')
    last?.focus()
    const event = new KeyboardEvent('keydown', { key: 'Tab', cancelable: true })
    popover.onKeydown(event)
    expect(document.activeElement).toBe(first)
    expect(event.defaultPrevented).toBe(true)

    window.dispatchEvent(new Event('resize'))

    expect(onClose).toHaveBeenCalledTimes(1)
    expect(popover.open.value).toBe(false)
    wrapper.unmount()
    anchor.remove()
    panel.remove()
  })

  it('restores focus only while the trigger remains connected', async () => {
    const connected = mountPopover()
    await connected.popover.show()
    connected.popover.toggle()
    await nextTick()
    expect(document.activeElement).toBe(connected.anchor)
    connected.wrapper.unmount()
    connected.anchor.remove()
    connected.panel.remove()

    const removed = mountPopover()
    await removed.popover.show()
    removed.anchor.remove()
    removed.popover.close(true)
    await nextTick()
    expect(document.activeElement).not.toBe(removed.anchor)
    removed.wrapper.unmount()
    removed.panel.remove()
  })
})
