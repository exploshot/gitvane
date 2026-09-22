import { reviewCountLabel } from '@/constants/reviewAnalysis'

export interface ReviewStackScope {
  title: string
  paths: readonly string[]
}

export const REVIEW_FILE_TREE_PATH_SEPARATOR = '/'
export const REVIEW_FILE_TREE_INDENT_PX = 12

function reviewFileCountLabel(count: number): string {
  return reviewCountLabel(count, 'file', 'files')
}

export const REVIEW_FILE_TREE_COPY = {
  directoryCount: reviewFileCountLabel,
  toggleDirectory: (name: string, collapsed: boolean): string => `${collapsed ? 'Expand' : 'Collapse'} ${name}`,
  scopeSummary: (title: string, fileCount: number): string => `${title} · ${reviewFileCountLabel(fileCount)}`,
  clearScope: 'Show every file',
  emptyScope: 'No file of this route entry has been loaded yet.',
} as const
