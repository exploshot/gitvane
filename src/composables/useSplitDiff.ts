import type { DiffLine } from '@/types/generated/bindings'

export function splitDiffRow(
  lines: readonly DiffLine[], oldStart: number | null, oldCount: number,
  nextStart: number | null, nextCount: number, offset: number,
): { old: DiffLine | null; next: DiffLine | null } {
  const old = oldStart !== null && offset < oldCount ? lines[oldStart + offset]! : null
  const next = nextStart !== null && offset < nextCount ? lines[nextStart + offset]! : null
  return { old, next }
}
