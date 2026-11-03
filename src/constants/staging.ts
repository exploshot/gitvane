import { LINE_SELECTION_COPY } from '@/constants/lineSelection'
import type { DiffHunk, HunkLineSelection } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const WORKING_CHANGES_OVERSCAN_ROWS = 8

export const STAGING_COPY = {
  stage: 'Stage',
  unstage: 'Unstage',
  stageAll: 'Stage All Changes',
  unstageAll: 'Unstage All Changes',
  stageFiltered: 'Stage matching files',
  unstageFiltered: 'Unstage matching files',
  discard: 'Discard hunk',
  cancel: 'Cancel',
  confirm: 'Permanently discard hunk',
  warning: 'This destroys uncommitted work and cannot be undone here.',
  invalid: 'The staging item is unavailable or has changed. Refresh and try again.',
  busy: 'Another staging operation is still running. Wait for it to finish.',
  waitingForLease: 'Waiting for the repository to become available…',
  leaseBusy: 'The repository stayed busy. Staging was not applied. Try again.',
  failed: 'The staging operation failed.',
  mutationFailed: 'The file mutation failed.',
  staging: 'Staging',
  unstaging: 'Unstaging',
  stageGlyph: '+',
  unstageGlyph: '−',
  stageFile: (path: string) => `Stage ${path}`,
  unstageFile: (path: string) => `Unstage ${path}`,
  hunkRange: (first: number, last: number) => `lines ${first}-${last}`,
  hunkControl: (action: string, path: string, range: string) => `${action} in ${path}, ${range}`,
  progress: (verb: string, current: number, total: number) => `${verb} ${current} of ${total}…`,
  failureCount: (count: number) => `${pluralize(count, 'file')} failed.`,
  failureDetail: (path: string, message: string) => `${path}: ${message}`,
} as const

export const STALE_HUNK_ERROR_CODE = 'stale_hunk_selection'

export const STALE_HUNK_REASON = {
  fileGone: 'fileGone',
  hunkChanged: 'hunkChanged',
  ambiguous: 'ambiguous',
  unselectable: 'unselectable',
  refreshFailed: 'refreshFailed',
  persistent: 'persistent',
} as const

export type StaleHunkReason = (typeof STALE_HUNK_REASON)[keyof typeof STALE_HUNK_REASON]

export const STALE_HUNK_COPY: Record<StaleHunkReason, (path: string) => string> = {
  fileGone: path => `${path} no longer has changes to stage.`,
  hunkChanged: path => `The hunk in ${path} was edited after the diff loaded and no longer matches. Select it again.`,
  ambiguous: path => `${path} now has several identical hunks, so the selected one cannot be told apart. Select it again.`,
  unselectable: path => `The matching hunk in ${path} cannot be staged partially.`,
  refreshFailed: path => `The diff of ${path} could not be refreshed, so the selected hunk was not applied.`,
  persistent: path => `${path} kept changing while the hunk was applied. Select it again.`,
}

export type StagingVerb = 'stage' | 'unstage'

export interface FileStagingBatch {
  pending: boolean
  progress: { verb: StagingVerb; current: number; total: number } | null
  failures: Array<{ path: string; message: string }>
}

export function emptyFileStagingBatch(): FileStagingBatch {
  return { pending: false, progress: null, failures: [] }
}

export interface DiscardConfirmation {
  id: string
  path: string
  header: string
  repoPath: string
  generation: number
  lines: HunkLineSelection
  hunk: DiffHunk
}

export function stagingKey(kind: 'file' | 'hunk' | 'source' | 'ignore', id: string): string {
  return JSON.stringify([kind, id])
}

export function hunkLineRange(hunk: Pick<DiffHunk, 'oldStart' | 'oldLines' | 'newStart' | 'newLines'>): string {
  const [start, lines] = hunk.newLines > 0 ? [hunk.newStart, hunk.newLines] : [hunk.oldStart, hunk.oldLines]
  return STAGING_COPY.hunkRange(start, start + Math.max(lines, 1) - 1)
}

export function hunkStageText(unstage: boolean, selectedCount: number): string {
  if (unstage) return selectedCount > 0 ? LINE_SELECTION_COPY.unstage : STAGING_COPY.unstage
  return selectedCount > 0 ? LINE_SELECTION_COPY.stage : STAGING_COPY.stage
}

export function hunkDiscardText(selectedCount: number): string {
  return selectedCount > 0 ? LINE_SELECTION_COPY.discard : STAGING_COPY.discard
}

export function hunkControlLabel(
  action: string, path: string, hunk: Pick<DiffHunk, 'oldStart' | 'oldLines' | 'newStart' | 'newLines'>,
): string {
  return STAGING_COPY.hunkControl(action, path, hunkLineRange(hunk))
}
