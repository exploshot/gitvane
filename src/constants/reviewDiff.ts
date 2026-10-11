import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { ReviewPriority } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const REVIEW_DIFF_PREFERENCES_KEY = 'gitvane.reviewDiffPreferences.v1'
export const REVIEW_DIFF_FALLBACK_PATCH_NAME = 'file.patch'
export const REVIEW_DIFF_DEFAULT_MODE: DiffMode = 'unified'
export const REVIEW_DIFF_SPLIT_MIN_WIDTH_PX = 720
export const REVIEW_OPEN_HUNK_LIMIT = 8
export const REVIEW_FILE_ROW_HEIGHT_PX = 28
export const REVIEW_FILE_LIST_OVERSCAN_ROWS = 8
export const REVIEW_FILE_PATH_TRUNCATE_LENGTH = 46
export const REVIEW_DIFF_MODE_OPTIONS: readonly { value: DiffMode; label: string }[] = [
  { value: 'unified', label: 'Unified' },
  { value: 'split', label: 'Split' },
]

export function truncateMiddlePath(path: string, maxLength: number): string {
  if (path.length <= maxLength || maxLength <= 1) return path
  const headLength = Math.ceil((maxLength - 1) / 2)
  const tailLength = Math.floor((maxLength - 1) / 2)
  return `${path.slice(0, headLength)}…${path.slice(path.length - tailLength)}`
}

export function reviewFilesCountLabel(total: number | null, loaded: number, hasMore: boolean): string {
  if (total !== null) return `${total}`
  return hasMore ? `${loaded}+` : `${loaded}`
}

const KNOWN_KIND_LABELS: Record<string, string> = {
  added: 'Added', removed: 'Deleted', deleted: 'Deleted', modified: 'Modified',
  renamed: 'Renamed', copied: 'Copied', changed: 'Modified', unchanged: 'Unchanged',
}

export function reviewDiffKindLabel(kind: string): string {
  return KNOWN_KIND_LABELS[kind.toLowerCase()] ?? kind
}

export const REVIEW_DIFF_COPY = {
  actions: 'More pull request actions',
  stackActions: 'Local stack actions',
  viewMode: 'View mode',
  downloadPatch: 'Download patch',
  previousFile: 'Previous file',
  nextFile: 'Next file',
  previousHunk: 'Previous hunk',
  nextHunk: 'Next hunk',
  previousFileShortcut: '[',
  nextFileShortcut: ']',
  previousHunkShortcut: 'Alt+[',
  nextHunkShortcut: 'Alt+]',
  navigationTooltip: (label: string, shortcut: string): string => `${label} · ${shortcut}`,
  files: 'Files',
  hunks: 'Hunks',
  noFiles: 'No changed files.',
  selectFile: 'Select a file to view its diff.',
  binary: 'Binary file — diff unavailable.',
  patchUnavailable: 'This provider did not return a patch for this file.',
  localPatchUnavailable: 'The local diff is unavailable for this file.',
  noHunks: 'No text hunks for this file.',
  hunkSummary: (index: number, total: number): string => `Hunk ${index} of ${total}`,
  addCommentGlyph: '+',
  fileActions: 'File actions',
  fileActionsGlyph: '…',
  collapsedHunks: (count: number): string => `${pluralize(count, 'hunk')} · expand`,
  expandAllHunks: 'Expand all',
  collapseAllHunks: 'Collapse all',
} as const

export const REVIEW_SCOPED_DIFF_COPY = {
  hiddenHunks: (count: number): string =>
    `${pluralize(count, 'hunk is', 'hunks are')} outside this node`,
  reveal: 'Show the whole file',
  restrict: 'Show only this node',
} as const

export const REVIEW_DIFF_STICKY_PX = {
  fileHeader: 42,
  hunkSummary: 30,
} as const

export function reviewOpenHunkCount(total: number, priority: ReviewPriority | null): number {
  if (priority === 'skim') return 0
  if (priority === 'primary') return total
  return Math.min(total, REVIEW_OPEN_HUNK_LIMIT)
}
