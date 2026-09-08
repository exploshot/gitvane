import { onBeforeUnmount, ref, watch } from 'vue'
import type { Ref } from 'vue'

export type ScrollbarResizeHandler = (element: HTMLElement, entries: readonly ResizeObserverEntry[] | null) => void

function measureScrollbarWidth(element: HTMLElement): number {
  return Math.max(0, element.offsetWidth - element.clientWidth)
}

export function useScrollbarWidth(
  element: Ref<HTMLElement | null>,
  onResize: ScrollbarResizeHandler = () => {},
): Ref<number> {
  const width = ref(0)
  let observer: ResizeObserver | null = null
  watch(element, (current) => {
    observer?.disconnect()
    observer = null
    if (current === null) {
      width.value = 0
      return
    }
    width.value = measureScrollbarWidth(current)
    onResize(current, null)
    if (typeof ResizeObserver !== 'function') return
    observer = new ResizeObserver((entries) => {
      width.value = measureScrollbarWidth(current)
      onResize(current, entries)
    })
    observer.observe(current)
  })
  onBeforeUnmount(() => { observer?.disconnect() })
  return width
}
