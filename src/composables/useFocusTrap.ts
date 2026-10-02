import { nextTick, onBeforeUnmount, ref, watch, type Ref } from 'vue'

import {
  MODAL_EMPTY_COUNT, MODAL_FIRST_INDEX, MODAL_FOCUSABLE_SELECTOR,
} from '@/constants/modal'

type FocusTrapOptions = {
  container: Ref<HTMLElement | null>,
  active: Ref<boolean>,
  onDismiss: () => void,
}

type FocusTrap = {
  focusable: () => HTMLElement[],
  onKeydown: (event: KeyboardEvent) => void,
}

function isVisible(element: HTMLElement): boolean {
  for (let ancestor: HTMLElement | null = element; ancestor !== null; ancestor = ancestor.parentElement) {
    if (ancestor.hidden || ancestor.getAttribute('aria-hidden') === 'true') return false
    const style = ancestor.ownerDocument.defaultView?.getComputedStyle(ancestor)
    if (style !== undefined && (style.display === 'none'
      || style.visibility === 'hidden' || style.visibility === 'collapse')) return false
  }
  return true
}

export function focusableWithin(root: HTMLElement | null): HTMLElement[] {
  if (root === null) return []
  return [...root.querySelectorAll<HTMLElement>(MODAL_FOCUSABLE_SELECTOR)].filter(isVisible)
}

export function trapTab(root: HTMLElement | null, event: KeyboardEvent): void {
  if (event.key !== 'Tab' || root === null) return
  const elements = focusableWithin(root)
  if (elements.length === MODAL_EMPTY_COUNT) {
    event.preventDefault()
    root.focus()
    return
  }
  const first = elements[MODAL_FIRST_INDEX]
  const last = elements[elements.length - 1]
  if (first === undefined || last === undefined) return
  const active = root.ownerDocument.activeElement ?? null
  if (event.shiftKey && (active === first || active === root)) {
    event.preventDefault()
    last.focus()
    return
  }
  if (!event.shiftKey && (active === last || active === root)) {
    event.preventDefault()
    first.focus()
  }
}

export function useFocusTrap(options: FocusTrapOptions): FocusTrap {
  const returnFocus = ref<HTMLElement | null>(null)

  function focusable(): HTMLElement[] {
    return focusableWithin(options.container.value)
  }

  function restore(): void {
    const target = returnFocus.value
    returnFocus.value = null
    if (target !== null && target.isConnected) target.focus()
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault()
      options.onDismiss()
      return
    }
    trapTab(options.container.value, event)
  }

  watch(options.active, async (open, previous) => {
    if (open) {
      const active = document.activeElement
      returnFocus.value = active instanceof HTMLElement ? active : null
      await nextTick()
      const elements = focusable()
      const target = elements.find(element => element.hasAttribute('autofocus'))
        ?? elements[MODAL_FIRST_INDEX]
      if (target === undefined) options.container.value?.focus()
      else target.focus()
      return
    }
    if (previous === true) restore()
  }, { immediate: true })

  onBeforeUnmount(restore)

  return { focusable, onKeydown }
}
