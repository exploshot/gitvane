import type { Ref } from 'vue'

import { trapTab, focusableWithin } from '@/composables/useFocusTrap'
import { CONTEXT_MENU_KEYS } from '@/constants/contextMenu'

type MenuInteractionOptions = {
  panel: Ref<HTMLElement | null>
  invoker: () => HTMLElement | null
  dismiss: () => void
}

export function useMenuInteraction(options: MenuInteractionOptions) {
  let anchorRect: DOMRect | null = null
  let keydown: ((event: KeyboardEvent) => void) | null = null

  function menuItems(): HTMLElement[] {
    return focusableWithin(options.panel.value)
  }

  function focusAt(index: number): void {
    const elements = menuItems()
    if (elements.length === 0) {
      options.panel.value?.focus()
      return
    }
    const bounded = ((index % elements.length) + elements.length) % elements.length
    elements[bounded]?.focus()
  }

  function onKeydown(event: KeyboardEvent): void {
    const elements = menuItems()
    const active = document.activeElement
    const index = active instanceof HTMLElement ? elements.indexOf(active) : -1
    if (event.key === CONTEXT_MENU_KEYS.next) {
      event.preventDefault()
      focusAt(index + 1)
      return
    }
    if (event.key === CONTEXT_MENU_KEYS.previous) {
      event.preventDefault()
      focusAt(index <= 0 ? elements.length - 1 : index - 1)
      return
    }
    if (event.key === CONTEXT_MENU_KEYS.first) {
      event.preventDefault()
      focusAt(0)
      return
    }
    if (event.key === CONTEXT_MENU_KEYS.last) {
      event.preventDefault()
      focusAt(elements.length - 1)
      return
    }
    trapTab(options.panel.value, event)
  }

  function triggerMoved(): boolean {
    const anchor = options.invoker()
    if (anchor === null || !anchor.isConnected || anchorRect === null) return true
    const current = anchor.getBoundingClientRect()
    return current.top !== anchorRect.top || current.left !== anchorRect.left
      || current.right !== anchorRect.right || current.bottom !== anchorRect.bottom
  }

  function onScroll(event: Event): void {
    if (event.target instanceof Node && options.panel.value?.contains(event.target) === true) return
    if (triggerMoved()) options.dismiss()
  }

  function onResize(): void {
    options.dismiss()
  }

  function start(handler: (event: KeyboardEvent) => void): void {
    stop()
    anchorRect = options.invoker()?.getBoundingClientRect() ?? null
    keydown = handler
    document.addEventListener('keydown', handler)
    document.addEventListener('scroll', onScroll, true)
    window.addEventListener('resize', onResize)
  }

  function stop(restore = false, beforeRestore?: () => void): void {
    if (keydown !== null) document.removeEventListener('keydown', keydown)
    document.removeEventListener('scroll', onScroll, true)
    window.removeEventListener('resize', onResize)
    keydown = null
    beforeRestore?.()
    if (!restore) return
    const target = options.invoker()
    if (target !== null && target.isConnected) target.focus()
  }

  return { focusFirst: () => focusAt(0), onKeydown, start, stop }
}
