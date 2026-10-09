export type CommitSelectionGesture = 'replace' | 'toggleCompare' | 'range'
export type CommitRangeResult =
  | { readonly status: 'resolved'; readonly shas: readonly string[] }
  | { readonly status: 'unresolved'; readonly reason: 'endpoint-missing' | 'index-unavailable' }

interface SelectionModifiers {
  readonly shiftKey: boolean
  readonly ctrlKey: boolean
  readonly metaKey: boolean
}

export function commitSelectionGesture(modifiers: SelectionModifiers): CommitSelectionGesture {
  if (modifiers.shiftKey) return 'range'
  if (modifiers.ctrlKey || modifiers.metaKey) return 'toggleCompare'
  return 'replace'
}

export function commitRange(order: readonly string[], anchor: string, target: string): CommitRangeResult {
  const anchorIndex = order.indexOf(anchor)
  const targetIndex = order.indexOf(target)
  if (anchorIndex < 0 || targetIndex < 0) return { status: 'unresolved', reason: 'endpoint-missing' }
  return { status: 'resolved', shas: order.slice(Math.min(anchorIndex, targetIndex), Math.max(anchorIndex, targetIndex) + 1) }
}

export function toggleComparePartner(current: string | null, sha: string): string | null {
  return current === sha ? null : sha
}
