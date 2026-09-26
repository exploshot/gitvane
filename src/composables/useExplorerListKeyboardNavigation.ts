import { computed, nextTick } from 'vue'
import type { ComputedRef, Ref } from 'vue'

type SelectableRow = { key: string; index: number }

export function useExplorerListKeyboardNavigation<T>(
  rows: ComputedRef<readonly T[]>,
  containerRef: Ref<HTMLElement | null>,
  rowHeightPx: number,
  selectableKey: (row: T) => string | null,
): (event: KeyboardEvent) => Promise<void> {
  const selectableRows = computed<SelectableRow[]>(() => rows.value.flatMap((row, index) => {
    const key = selectableKey(row)
    return key === null ? [] : [{ key, index }]
  }))

  return async (event: KeyboardEvent): Promise<void> => {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return
    const container = containerRef.value
    const available = selectableRows.value
    if (container === null || available.length === 0) return
    const target = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-ref]') : null
    const current = available.findIndex(row => row.key === target?.dataset.ref)
    const position = event.key === 'Home' ? 0 : event.key === 'End' ? available.length - 1
      : current < 0 ? 0 : Math.max(0, Math.min(available.length - 1, current + (event.key === 'ArrowDown' ? 1 : -1)))
    const selected = available[position]
    if (selected === undefined) return
    event.preventDefault()
    const top = selected.index * rowHeightPx
    if (top < container.scrollTop) container.scrollTop = top
    else if (top + rowHeightPx > container.scrollTop + container.clientHeight) {
      container.scrollTop = top + rowHeightPx - container.clientHeight
    }
    container.dispatchEvent(new Event('scroll'))
    await nextTick()
    const mounted = [...container.querySelectorAll<HTMLElement>('[data-ref]')].find(row => row.dataset.ref === selected.key)
    mounted?.querySelector<HTMLButtonElement>('[data-ui="explorer-select-ref"]')?.focus()
  }
}
