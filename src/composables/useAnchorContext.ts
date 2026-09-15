import type { DiffLine, DiffSide } from '@/types/generated/bindings'

export function resolveDiffSide(line: DiffLine): DiffSide {
  return line.newLineno !== null ? 'new' : 'old'
}

// see NGG-232 m5: null means neither side has a real line number; callers
// must refuse the action instead of anchoring at a fabricated line 0.
export function resolveLineNumber(line: DiffLine): number | null {
  return line.newLineno ?? line.oldLineno ?? null
}
