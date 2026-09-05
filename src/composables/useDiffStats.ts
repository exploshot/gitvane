import { DIFF_STAT_BAR_SEGMENTS } from '@/constants/repositoryView'
import type { DiffFile, DiffLineOrigin } from '@/types/generated/bindings'

export interface DiffStats {
  additions: number
  deletions: number
}

export function fileDiffStats(file: DiffFile): DiffStats {
  return file.hunks.reduce<DiffStats>((totals, hunk) => hunk.lines.reduce<DiffStats>((counts, line) => ({
    additions: counts.additions + (line.origin === 'addition' ? 1 : 0),
    deletions: counts.deletions + (line.origin === 'deletion' ? 1 : 0),
  }), totals), { additions: 0, deletions: 0 })
}

export function totalDiffStats(files: readonly DiffFile[]): DiffStats {
  return files.reduce<DiffStats>((totals, file) => {
    const stats = fileDiffStats(file)
    return { additions: totals.additions + stats.additions, deletions: totals.deletions + stats.deletions }
  }, { additions: 0, deletions: 0 })
}

export function diffStatBar(stats: DiffStats): DiffLineOrigin[] {
  const total = stats.additions + stats.deletions
  if (total === 0) return []
  const proportional = Math.round((stats.additions / total) * DIFF_STAT_BAR_SEGMENTS)
  const floor = stats.additions > 0 ? 1 : 0
  const ceiling = stats.deletions > 0 ? DIFF_STAT_BAR_SEGMENTS - 1 : DIFF_STAT_BAR_SEGMENTS
  const additions = Math.min(ceiling, Math.max(floor, proportional))
  return Array.from({ length: DIFF_STAT_BAR_SEGMENTS }, (_, index): DiffLineOrigin =>
    index < additions ? 'addition' : 'deletion')
}

export function diffFilePath(file: DiffFile): string | null {
  return file.newPath ?? file.oldPath
}
