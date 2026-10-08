import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import { pluralize } from '@/utils/pluralize'

export interface ReviewStackScope {
  title: string
  paths: readonly string[]
}

export const REVIEW_FILE_TREE_PATH_SEPARATOR = '/'

function reviewFileCountLabel(count: number): string {
  return pluralize(count, 'file')
}

export const REVIEW_FILE_TREE_COPY = {
  directoryCount: reviewFileCountLabel,
  toggleDirectory: (name: string, collapsed: boolean): string => `${collapsed ? 'Expand' : 'Collapse'} ${name}`,
  scopeSummary: (title: string, fileCount: number): string => `${title} · ${reviewFileCountLabel(fileCount)}`,
  renamedPath: (path: string, previousPath: string): string => `${path} ${REVIEW_ANALYSIS_COPY.renamedFrom(previousPath)}`,
  clearScope: 'Show every file',
  emptyScope: 'No file of this route entry has been loaded yet.',
} as const
