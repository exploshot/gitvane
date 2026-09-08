import { shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

import type { DiffHunk, HunkSelection } from '@/types/generated/bindings'

export function useDiffLineSelection(hunks: Readonly<Ref<readonly DiffHunk[]>>, contextKey: Readonly<Ref<string>>) {
  const chosen = shallowRef(new Map<string, ReadonlySet<number>>())
  function clearAll(): void { chosen.value = new Map() }
  watch([hunks, contextKey], clearAll, { flush: 'sync' })

  function toggle(hunk: DiffHunk, index: number): void {
    if (hunk.selection === null || !hunks.value.includes(hunk)
      || !Number.isInteger(index) || index < 0 || index >= hunk.lines.length
      || hunk.lines[index]!.origin === 'context') return
    const id = hunk.selection.id
    const next = new Set(chosen.value.get(id))
    if (next.has(index)) next.delete(index)
    else next.add(index)
    chosen.value = new Map(chosen.value).set(id, next)
  }

  function clear(hunk: DiffHunk): void {
    if (hunk.selection === null) return
    const next = new Map(chosen.value)
    next.delete(hunk.selection.id)
    chosen.value = next
  }

  function selected(hunk: DiffHunk, index: number | null): boolean {
    return index !== null && hunk.selection !== null && chosen.value.get(hunk.selection.id)?.has(index) === true
  }

  function count(hunk: DiffHunk): number {
    return hunk.selection === null ? 0 : chosen.value.get(hunk.selection.id)?.size ?? 0
  }

  function selection(hunk: DiffHunk): HunkSelection | null {
    if (hunk.selection === null) return null
    const indices = [...(chosen.value.get(hunk.selection.id) ?? [])].sort((a, b) => a - b)
    return { id: hunk.selection.id, lines: indices.length === 0
      ? { kind: 'wholeHunk' } : { kind: 'lines', lineIndices: indices } }
  }

  return { toggle, clear, clearAll, selected, count, selection }
}
