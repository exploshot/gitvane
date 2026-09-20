import type { ReviewSection } from '@/types/generated/bindings'

export function reviewSectionDiffstat(section: ReviewSection): { added: number; removed: number } {
  return section.changedLineRanges.reduce(
    (stat, range) => {
      const lines = Math.max(0, range.lineEnd - range.lineStart) + 1
      return range.side === 'new'
        ? { added: stat.added + lines, removed: stat.removed }
        : { added: stat.added, removed: stat.removed + lines }
    },
    { added: 0, removed: 0 },
  )
}
