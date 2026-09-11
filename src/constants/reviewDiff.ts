import type { DiffMode } from '@/constants/repositoryWorkbench'

export const REVIEW_DIFF_PREFERENCES_KEY = 'gitvane.reviewDiffPreferences.v1'
export const REVIEW_DIFF_FALLBACK_PATCH_NAME = 'file.patch'
export const REVIEW_DIFF_DEFAULT_MODE: DiffMode = 'unified'
export const REVIEW_DIFF_MODE_OPTIONS: readonly { value: DiffMode; label: string }[] = [
  { value: 'unified', label: 'Unified' },
  { value: 'split', label: 'Split' },
]

const KNOWN_KIND_LABELS: Record<string, string> = {
  added: 'Added', removed: 'Deleted', deleted: 'Deleted', modified: 'Modified',
  renamed: 'Renamed', copied: 'Copied', changed: 'Modified', unchanged: 'Unchanged',
}

export function reviewDiffKindLabel(kind: string): string {
  return KNOWN_KIND_LABELS[kind.toLowerCase()] ?? kind
}

export const REVIEW_DIFF_COPY = {
  viewMode: 'View mode',
  downloadPatch: 'Download patch',
  previousFile: 'Previous file',
  nextFile: 'Next file',
  previousHunk: 'Previous hunk',
  nextHunk: 'Next hunk',
  files: 'Files',
  noFiles: 'No changed files.',
  selectFile: 'Select a file to view its diff.',
  binary: 'Binary file — diff unavailable.',
  patchUnavailable: 'This provider did not return a patch for this file.',
  noHunks: 'No text hunks for this file.',
  hunkSummary: (index: number, total: number): string => `Hunk ${index} of ${total}`,
} as const
