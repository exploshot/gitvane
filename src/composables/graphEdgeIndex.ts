import type { CommitGraphEdge, CommitGraphRow } from '@/composables/useCommitGraphLayout'
import { COMMIT_GRAPH_LANE_COLORS, projectedGraphLane } from '@/constants/graph'

interface Entry { row: CommitGraphRow; edge: CommitGraphEdge; order: number; group: string }
interface Bucket { coordinate: number; entries: Entry[]; prefix: Entry[]; suffix: Entry[] }
interface Node {
  entry: Entry; minimumSource: number; maximumSource: number; minimumParent: number; maximumParent: number
  left: Node | null; right: Node | null
}
interface Group { sources: Bucket[]; parents: Bucket[]; root: Node | null }

function compare(a: Entry, b: Entry): number { return a.row.row - b.row.row || a.order - b.order }
function earlier(a: Entry, b: Entry): Entry { return compare(a, b) <= 0 ? a : b }
function source(entry: Entry): number { return entry.row.row }
function parent(entry: Entry): number { return entry.edge.parentRow }

function lowerBound<T>(items: readonly T[], coordinate: (item: T) => number, value: number): number {
  let first = 0
  let last = items.length
  while (first < last) {
    const middle = first + Math.floor((last - first) / 2)
    if (coordinate(items[middle]) < value) first = middle + 1
    else last = middle
  }
  return first
}

function buckets(entries: Entry[], coordinate: (entry: Entry) => number, opposite: (entry: Entry) => number): Bucket[] {
  const groups = new Map<number, Entry[]>()
  for (const entry of entries) {
    const key = coordinate(entry)
    const group = groups.get(key)
    if (group === undefined) groups.set(key, [entry])
    else group.push(entry)
  }
  return [...groups].sort(([a], [b]) => a - b).map(([coordinate, entries]) => {
    entries.sort((a, b) => opposite(a) - opposite(b) || compare(a, b))
    const prefix: Entry[] = []
    const suffix: Entry[] = []
    for (let index = 0; index < entries.length; index++) {
      prefix[index] = index === 0 ? entries[index] : earlier(prefix[index - 1], entries[index])
    }
    for (let index = entries.length - 1; index >= 0; index--) {
      suffix[index] = index === entries.length - 1 ? entries[index] : earlier(suffix[index + 1], entries[index])
    }
    return { coordinate, entries, prefix, suffix }
  })
}

function tree(entries: Entry[], first: number, last: number): Node | null {
  if (first >= last) return null
  const middle = first + Math.floor((last - first) / 2)
  const entry = entries[middle]
  const left = tree(entries, first, middle)
  const right = tree(entries, middle + 1, last)
  return {
    entry, left, right,
    minimumSource: Math.min(source(entry), left?.minimumSource ?? source(entry), right?.minimumSource ?? source(entry)),
    maximumSource: Math.max(source(entry), left?.maximumSource ?? source(entry), right?.maximumSource ?? source(entry)),
    minimumParent: Math.min(parent(entry), left?.minimumParent ?? parent(entry), right?.minimumParent ?? parent(entry)),
    maximumParent: Math.max(parent(entry), left?.maximumParent ?? parent(entry), right?.maximumParent ?? parent(entry)),
  }
}

function crossing(node: Node | null, low: number, high: number, forward: boolean): Entry | null {
  if (node === null) return null
  if (forward ? node.minimumSource > low || node.maximumParent < high : node.maximumSource < high || node.minimumParent > low) return null
  const left = crossing(node.left, low, high, forward)
  if (left !== null) return left
  const entry = node.entry
  if (forward ? source(entry) <= low && parent(entry) >= high : source(entry) >= high && parent(entry) <= low) return entry
  return crossing(node.right, low, high, forward)
}

// NGG-160: index projected endpoints so offscreen duplicates never enter the draw loop.
// Prefix/suffix representatives preserve the first painted edge after clipping.
export function graphEdgeIndex(rows: readonly CommitGraphRow[]) {
  const grouped = new Map<string, Map<string, Entry>>()
  let order = 0
  for (const row of rows) {
    for (const edge of row.edges) {
      const key = `${projectedGraphLane(row.lane)}:${projectedGraphLane(edge.parentLane)}:${row.lane % COMMIT_GRAPH_LANE_COLORS.length}`
      let entries = grouped.get(key)
      if (entries === undefined) { entries = new Map(); grouped.set(key, entries) }
      const geometry = `${row.row}:${edge.parentRow}`
      if (!entries.has(geometry)) entries.set(geometry, { row, edge, order, group: key })
      order++
    }
  }
  const groups: Group[] = [...grouped.values()].map(values => {
    const entries = [...values.values()].sort(compare)
    return { sources: buckets(entries, source, parent), parents: buckets(entries, parent, source), root: tree(entries, 0, entries.length) }
  })
  return (first: number, last: number): CommitGraphRow[] => {
    if (first >= last) return []
    const low = first - 1
    const high = last
    const selected = new Map<string, Entry>()
    const clipped = (value: number) => Math.max(low - 1, Math.min(high + 1, value))
    function add(entry: Entry | null | undefined): void {
      if (entry === null || entry === undefined) return
      if (Math.min(source(entry), parent(entry)) >= last || Math.max(source(entry), parent(entry)) < first) return
      const key = `${entry.group}:${clipped(source(entry))}:${clipped(parent(entry))}`
      const previous = selected.get(key)
      selected.set(key, previous === undefined ? entry : earlier(previous, entry))
    }
    function endpoints(groups: Bucket[], opposite: (entry: Entry) => number, includeInterior: boolean): void {
      const start = lowerBound(groups, bucket => bucket.coordinate, low)
      const end = lowerBound(groups, bucket => bucket.coordinate, high + 1)
      for (let index = start; index < end; index++) {
        const bucket = groups[index]
        const firstInside = lowerBound(bucket.entries, opposite, low)
        const firstAbove = lowerBound(bucket.entries, opposite, high + 1)
        add(bucket.prefix[firstInside - 1])
        add(bucket.suffix[firstAbove])
        if (includeInterior) for (let entry = firstInside; entry < firstAbove; entry++) add(bucket.entries[entry])
      }
    }
    for (const group of groups) {
      endpoints(group.sources, parent, true)
      endpoints(group.parents, source, false)
      add(crossing(group.root, low - 1, high + 1, true))
      add(crossing(group.root, low - 1, high + 1, false))
    }
    const result = new Map<CommitGraphRow, CommitGraphRow>()
    for (const entry of [...selected.values()].sort(compare)) {
      let row = result.get(entry.row)
      if (row === undefined) {
        row = { sha: entry.row.sha, row: entry.row.row, lane: entry.row.lane, edges: [] }
        result.set(entry.row, row)
      }
      row.edges.push(entry.edge)
    }
    return [...result.values()]
  }
}
