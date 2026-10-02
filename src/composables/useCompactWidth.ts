import { ref, watch } from 'vue'
import type { Ref } from 'vue'

export function useCompactWidth(element: Ref<HTMLElement | null>, belowPx: number): Ref<boolean> {
  const compact = ref(false)
  watch(element, (target, _, onCleanup) => {
    if (target === null) return
    const measure = (width: number) => { if (width > 0) compact.value = width < belowPx }
    measure(target.clientWidth)
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(entries => {
      const entry = entries.find(item => item.target === target)
      if (entry !== undefined) measure(entry.contentRect.width)
    })
    observer.observe(target)
    onCleanup(() => observer.disconnect())
  }, { immediate: true })
  return compact
}
