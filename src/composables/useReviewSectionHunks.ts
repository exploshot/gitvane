import type { DiffHunk, ReviewAnchor } from '@/types/generated/bindings'

export interface ScopedReviewHunks {
  visible: readonly DiffHunk[]
  hiddenCount: number
}

function hunkOverlapsRange(hunk: DiffHunk, range: ReviewAnchor): boolean {
  const start = range.side === 'new' ? hunk.newStart : hunk.oldStart
  const length = range.side === 'new' ? hunk.newLines : hunk.oldLines
  if (length <= 0) return false
  const rangeStart = Math.min(range.lineStart, range.lineEnd)
  const rangeEnd = Math.max(range.lineStart, range.lineEnd)
  return start <= rangeEnd && rangeStart <= start + length - 1
}

export function scopeHunksToChangedRanges(
  hunks: readonly DiffHunk[],
  changedRanges: readonly ReviewAnchor[],
): ScopedReviewHunks {
  if (changedRanges.length === 0) return { visible: hunks, hiddenCount: 0 }
  const visible = hunks.filter((hunk) => changedRanges.some((range) => hunkOverlapsRange(hunk, range)))
  return { visible, hiddenCount: hunks.length - visible.length }
}
