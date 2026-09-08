import { onScopeDispose, watch } from 'vue'
import type { Ref } from 'vue'

export function useDiffStatsViewport(container: Ref<HTMLElement | null>, prioritize: (paths: readonly string[]) => void) {
  let frame: number | null = null
  function refresh(): void {
    if (frame !== null) return
    frame = requestAnimationFrame(() => {
      frame = null
      const element = container.value
      if (element === null) return
      const bounds = element.getBoundingClientRect()
      const paths = Array.from(element.querySelectorAll<HTMLElement>('[data-commit-file-path]')).flatMap(row => {
        const position = row.getBoundingClientRect()
        const path = row.dataset.commitFilePath
        return path !== undefined && position.bottom > bounds.top && position.top < bounds.bottom ? [path] : []
      })
      prioritize(paths)
    })
  }
  watch(container, (element, previous) => {
    previous?.removeEventListener('scroll', refresh)
    element?.addEventListener('scroll', refresh, { passive: true })
    refresh()
  }, { flush: 'post' })
  onScopeDispose(() => {
    container.value?.removeEventListener('scroll', refresh)
    if (frame !== null) cancelAnimationFrame(frame)
  })
  return { refresh }
}
