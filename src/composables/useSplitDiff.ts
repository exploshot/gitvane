import type { DiffLine } from '@/types/generated/bindings'

export interface SplitDiffRow { old: DiffLine | null; next: DiffLine | null }
export function splitDiffLines(lines: readonly DiffLine[]): SplitDiffRow[] {
  const result: SplitDiffRow[] = []
  let old: DiffLine[] = []
  let next: DiffLine[] = []
  function flush(): void {
    for (let index = 0; index < Math.max(old.length, next.length); index += 1) {
      result.push({ old: old[index] ?? null, next: next[index] ?? null })
    }
    old = []
    next = []
  }
  for (const line of lines) {
    if (line.origin === 'context') { flush(); result.push({ old: line, next: line }) }
    else if (line.origin === 'deletion') { if (next.length > 0) flush(); old.push(line) }
    else next.push(line)
  }
  flush()
  return result
}
