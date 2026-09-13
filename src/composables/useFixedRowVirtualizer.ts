import { computed, onBeforeUnmount, ref, watch } from 'vue'
import type { ComputedRef, Ref } from 'vue'

export interface FixedRowRange { first: number; last: number }

export interface FixedRowVirtualizer<T> {
  containerRef: Ref<HTMLElement | null>
  visibleItems: ComputedRef<T[]>
  range: ComputedRef<FixedRowRange>
  totalHeightPx: ComputedRef<number>
  onScroll: (event: Event) => void
  scrollTo: (topPx: number) => void
}

export function useFixedRowVirtualizer<T>(
  items: ComputedRef<readonly T[]>,
  rowHeightPx: number,
  overscanRows: number,
): FixedRowVirtualizer<T> {
  const containerRef = ref<HTMLElement | null>(null)
  const scrollTop = ref(0)
  const viewportHeight = ref(0)
  let observer: ResizeObserver | null = null

  watch(containerRef, (current) => {
    observer?.disconnect()
    observer = null
    if (current === null) {
      viewportHeight.value = 0
      return
    }
    viewportHeight.value = current.clientHeight
    if (typeof ResizeObserver !== 'function') return
    observer = new ResizeObserver((entries) => {
      const entry = entries[0]
      if (entry !== undefined) viewportHeight.value = entry.contentRect.height
    })
    observer.observe(current)
  })
  onBeforeUnmount(() => observer?.disconnect())

  function onScroll(event: Event): void {
    scrollTop.value = (event.target as HTMLElement).scrollTop
  }

  const totalHeightPx = computed(() => items.value.length * rowHeightPx)

  function scrollTo(topPx: number): void {
    const container = containerRef.value
    if (container === null) return
    const maxScrollTop = Math.max(0, totalHeightPx.value - viewportHeight.value)
    scrollTop.value = Math.min(Math.max(0, topPx), maxScrollTop)
    container.scrollTop = scrollTop.value
  }

  const range = computed<FixedRowRange>(() => {
    const first = Math.max(0, Math.floor(scrollTop.value / rowHeightPx) - overscanRows)
    const visibleCount = Math.ceil(viewportHeight.value / rowHeightPx) + 1 + overscanRows * 2
    return { first, last: Math.min(items.value.length, first + visibleCount) }
  })
  const visibleItems = computed(() => items.value.slice(range.value.first, range.value.last))

  watch([items, viewportHeight], () => {
    const maxScrollTop = Math.max(0, totalHeightPx.value - viewportHeight.value)
    scrollTop.value = Math.min(scrollTop.value, maxScrollTop)
    if (containerRef.value !== null) containerRef.value.scrollTop = scrollTop.value
  })

  return { containerRef, visibleItems, range, totalHeightPx, onScroll, scrollTo }
}
