import type { DiffHunk, DiffLine, DiffSide } from '@/types/generated/bindings'

const ANCHOR_CONTEXT_LINES = 3

// see NGG-232: approximates review_anchor.rs:392 context_hash for local drift
// detection only; not the authoritative hash until NGG-342 exposes it via IPC.
export function buildPlaceholderContextHash(hunk: DiffHunk, targetIndex: number): string {
  const lines = hunk.lines.map((line) => line.content)
  const leading = lines.slice(Math.max(0, targetIndex - ANCHOR_CONTEXT_LINES), targetIndex)
  const trailing = lines.slice(targetIndex + 1, targetIndex + 1 + ANCHOR_CONTEXT_LINES)
  const target = lines[targetIndex] ?? ''
  return [...leading, `>>${target}`, ...trailing].join('␟')
}

export function resolveDiffSide(line: DiffLine): DiffSide {
  return line.newLineno !== null ? 'new' : 'old'
}

export function resolveLineNumber(line: DiffLine): number {
  return line.newLineno ?? line.oldLineno ?? 0
}
