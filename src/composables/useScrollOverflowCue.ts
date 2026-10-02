import { onBeforeUnmount, ref, watch } from 'vue'
import type { Ref } from 'vue'

export const SCROLL_OVERFLOW_TOLERANCE_PX = 1

export function hasContentBelow(element: Pick<HTMLElement, 'scrollTop' | 'clientHeight' | 'scrollHeight'>): boolean {
  return element.scrollHeight - element.scrollTop - element.clientHeight > SCROLL_OVERFLOW_TOLERANCE_PX
}

export function useScrollOverflowCue(scroller: Ref<HTMLElement | null>, content: Ref<HTMLElement | null>) {
  const moreBelow = ref(false)
  function update(): void {
    moreBelow.value = scroller.value !== null && hasContentBelow(scroller.value)
  }
  const stop = watch([scroller, content], ([currentScroller, currentContent], _, onCleanup) => {
    update()
    if (currentScroller === null || typeof ResizeObserver !== 'function') return
    const observer = new ResizeObserver(update)
    observer.observe(currentScroller)
    if (currentContent !== null) observer.observe(currentContent)
    onCleanup(() => observer.disconnect())
  }, { flush: 'post' })
  onBeforeUnmount(stop)
  return { moreBelow, update }
}
