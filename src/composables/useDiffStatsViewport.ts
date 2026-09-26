import { onScopeDispose, watch } from 'vue'
import type { Ref } from 'vue'

const FILE_LIST_SELECTOR = '[data-diff-stats-list]'
const FILE_ROW_SELECTOR = '[data-commit-file-path]'
type Subscriber = (paths: readonly string[]) => void
type Viewport = { frame: number | null; subscribers: Set<Subscriber>; refresh: () => void }
const viewports = new WeakMap<HTMLElement, Viewport>()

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

function visiblePaths(element: HTMLElement): string[] {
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
  return paths
}

function subscribe(element: HTMLElement, subscriber: Subscriber): Viewport {
  let viewport = viewports.get(element)
  if (viewport === undefined) {
    const created: Viewport = {
      frame: null,
      subscribers: new Set(),
      refresh: () => {
        if (created.frame !== null) return
        created.frame = requestAnimationFrame(() => {
          created.frame = null
          const paths = visiblePaths(element)
          for (const notify of created.subscribers) notify(paths)
        })
      },
    }
    viewport = created
    viewports.set(element, viewport)
    element.addEventListener('scroll', viewport.refresh, { passive: true })
  }
  viewport.subscribers.add(subscriber)
  viewport.refresh()
  return viewport
}

function unsubscribe(element: HTMLElement, viewport: Viewport, subscriber: Subscriber): void {
  viewport.subscribers.delete(subscriber)
  if (viewport.subscribers.size !== 0) return
  element.removeEventListener('scroll', viewport.refresh)
  if (viewport.frame !== null) cancelAnimationFrame(viewport.frame)
  viewports.delete(element)
}

export function useDiffStatsViewport(container: Ref<HTMLElement | null>, prioritize: Subscriber) {
  let attached: HTMLElement | null = null
  let viewport: Viewport | null = null
  const notify: Subscriber = paths => prioritize(paths)
  function refresh(): void {
    viewport?.refresh()
  }
  watch(container, element => {
    if (attached !== null && viewport !== null) unsubscribe(attached, viewport, notify)
    attached = element
    viewport = element === null ? null : subscribe(element, notify)
  }, { flush: 'post' })
  onScopeDispose(() => {
    if (attached !== null && viewport !== null) unsubscribe(attached, viewport, notify)
  })
  return { refresh }
}
