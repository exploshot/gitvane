import { onScopeDispose, watch } from 'vue'
import type { Ref } from 'vue'

const FILE_LIST_SELECTOR = '[data-diff-stats-list]'
const FILE_ROW_SELECTOR = '[data-commit-file-path]'

function firstVisibleRow(rows: readonly HTMLElement[], top: number): number {
  let first = 0
  let end = rows.length
  while (first < end) {
    const middle = Math.floor((first + end) / 2)
    if (rows[middle].getBoundingClientRect().bottom <= top) first = middle + 1
    else end = middle
  }
  return first
}

export function useDiffStatsViewport(container: Ref<HTMLElement | null>, prioritize: (paths: readonly string[]) => void) {
  let frame: number | null = null
  function refresh(): void {
    if (frame !== null) return
    frame = requestAnimationFrame(() => {
      frame = null
      const element = container.value
      if (element === null) return
      const bounds = element.getBoundingClientRect()
      const lists = element.matches(FILE_LIST_SELECTOR)
        ? [element]
        : Array.from(element.querySelectorAll<HTMLElement>(FILE_LIST_SELECTOR))
      const roots = lists.length === 0 ? [element] : lists
      const paths: string[] = []
      for (const list of roots) {
        if (list.style.display === 'none') continue
        const listBounds = list === element ? bounds : list.getBoundingClientRect()
        const top = Math.max(bounds.top, listBounds.top)
        const bottom = Math.min(bounds.bottom, listBounds.bottom)
        if (top >= bottom) continue
        const rows = Array.from(list.querySelectorAll<HTMLElement>(FILE_ROW_SELECTOR))
        for (let index = firstVisibleRow(rows, top); index < rows.length; index += 1) {
          const row = rows[index]
          const position = row.getBoundingClientRect()
          if (position.top >= bottom) break
          const path = row.dataset.commitFilePath
          if (path !== undefined) paths.push(path)
        }
      }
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
