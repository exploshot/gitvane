export type CommitSelectionGesture = 'replace' | 'toggleCompare' | 'range'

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

export function commitRange(order: readonly string[], anchor: string, target: string): readonly string[] {
  const anchorIndex = order.indexOf(anchor)
  const targetIndex = order.indexOf(target)
  if (anchorIndex < 0 || targetIndex < 0) return [anchor, target]
  return order.slice(Math.min(anchorIndex, targetIndex), Math.max(anchorIndex, targetIndex) + 1)
}

export function toggleComparePartner(current: string | null, sha: string): string | null {
  return current === sha ? null : sha
}
