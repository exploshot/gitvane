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
  const stop = watch(element, (current, _, onCleanup) => {
    if (current === null) {
      width.value = 0
      return
    }
    width.value = measureScrollbarWidth(current)
    onResize(current, null)
    if (typeof ResizeObserver !== 'function') return
    let active = true
    let frame: number | null = null
    let latestEntries: readonly ResizeObserverEntry[] = []
    const observer = new ResizeObserver(entries => {
      if (!active) return
      latestEntries = entries
      if (frame !== null) return
      frame = requestAnimationFrame(() => {
        frame = null
        if (!active) return
        width.value = measureScrollbarWidth(current)
        onResize(current, latestEntries)
      })
    })
    onCleanup(() => {
      active = false
      observer.disconnect()
      if (frame !== null) cancelAnimationFrame(frame)
    })
    observer.observe(current)
  })
  onBeforeUnmount(stop)
  return width
}
