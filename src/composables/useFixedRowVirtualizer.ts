import { computed, onBeforeUnmount, ref, unref, watch } from 'vue'
import type { ComputedRef, MaybeRef, Ref } from 'vue'

export interface FixedRowRange { first: number; last: number }

export interface FixedRowVirtualizerOptions { clampScroll?: boolean }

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
  rowHeightPx: MaybeRef<number>,
  overscanRows: number,
  options: FixedRowVirtualizerOptions = {},
): FixedRowVirtualizer<T> {
  const containerRef = ref<HTMLElement | null>(null)
  const scrollTop = ref(0)
  const viewportHeight = ref(0)
  const stop = watch(containerRef, (current, _, onCleanup) => {
    if (current === null) {
      viewportHeight.value = 0
      return
    }
    scrollTop.value = current.scrollTop
    viewportHeight.value = current.clientHeight
    if (typeof ResizeObserver !== 'function') return
    let active = true
    let frame: number | null = null
    let latestHeight = viewportHeight.value
    const observer = new ResizeObserver(entries => {
      if (!active) return
      const entry = entries.find(candidate => candidate.target === current)
      if (entry === undefined) return
      latestHeight = entry.contentRect.height
      if (frame !== null) return
      frame = requestAnimationFrame(() => {
        frame = null
        if (active) viewportHeight.value = latestHeight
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

  function onScroll(event: Event): void {
    scrollTop.value = (event.target as HTMLElement).scrollTop
  }

  const totalHeightPx = computed(() => items.value.length * unref(rowHeightPx))

  function scrollTo(topPx: number): void {
    const container = containerRef.value
    if (container === null) return
    const maxScrollTop = Math.max(0, totalHeightPx.value - viewportHeight.value)
    scrollTop.value = Math.min(Math.max(0, topPx), maxScrollTop)
    container.scrollTop = scrollTop.value
  }

  const range = computed<FixedRowRange>(() => {
    const height = unref(rowHeightPx)
    const first = Math.max(0, Math.floor(scrollTop.value / height) - overscanRows)
    const visibleCount = Math.ceil(viewportHeight.value / height) + 1 + overscanRows * 2
    return { first, last: Math.min(items.value.length, first + visibleCount) }
  })
  const visibleItems = computed(() => items.value.slice(range.value.first, range.value.last))

  if (options.clampScroll !== false) watch([items, viewportHeight, totalHeightPx], () => {
    const maxScrollTop = Math.max(0, totalHeightPx.value - viewportHeight.value)
    scrollTop.value = Math.min(scrollTop.value, maxScrollTop)
    if (containerRef.value !== null) containerRef.value.scrollTop = scrollTop.value
  })

  return { containerRef, visibleItems, range, totalHeightPx, onScroll, scrollTo }
}
