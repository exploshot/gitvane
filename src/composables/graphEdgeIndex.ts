import type { CommitGraphRow } from '@/composables/useCommitGraphLayout'

interface Entry { row: CommitGraphRow; first: number; last: number }
interface Node { entry: Entry; maximum: number; left: Node | null; right: Node | null }

export function graphEdgeIndex(rows: readonly CommitGraphRow[]) {
  const entries: Entry[] = []
  for (const row of rows) {
    if (row.edges.length === 0) continue
    let first = row.row
    let last = row.row
    for (const edge of row.edges) {
      first = Math.min(first, edge.parentRow)
      last = Math.max(last, edge.parentRow)
    }
    entries.push({ row, first, last })
  }
  entries.sort((a, b) => a.first - b.first || a.row.row - b.row.row)
  function build(first: number, last: number): Node | null {
    if (first >= last) return null
    const middle = first + Math.floor((last - first) / 2)
    const entry = entries[middle]
    const left = build(first, middle)
    const right = build(middle + 1, last)
    return { entry, left, right, maximum: Math.max(entry.last, left?.maximum ?? entry.last, right?.maximum ?? entry.last) }
  }
  const root = build(0, entries.length)
  return (first: number, last: number): CommitGraphRow[] => {
    const matches: CommitGraphRow[] = []
    if (first >= last) return matches
    function visit(node: Node | null): void {
      if (node === null || node.maximum < first) return
      visit(node.left)
      if (node.entry.first >= last) return
      if (node.entry.last >= first) matches.push(node.entry.row)
      visit(node.right)
    }
    visit(root)
    return matches.sort((a, b) => a.row - b.row)
  }
}
