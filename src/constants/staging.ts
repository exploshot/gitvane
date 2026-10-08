import type { HunkLineSelection } from '@/types/generated/bindings'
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
  failed: 'The staging operation failed.',
  mutationFailed: 'The file mutation failed.',
  staging: 'Staging',
  unstaging: 'Unstaging',
  stageGlyph: '+',
  unstageGlyph: '−',
  stageFile: (path: string) => `Stage ${path}`,
  unstageFile: (path: string) => `Unstage ${path}`,
  progress: (verb: string, current: number, total: number) => `${verb} ${current} of ${total}…`,
  failureCount: (count: number) => `${pluralize(count, 'file')} failed.`,
  failureDetail: (path: string, message: string) => `${path}: ${message}`,
} as const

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
}

export function stagingKey(kind: 'file' | 'hunk' | 'source' | 'ignore', id: string): string {
  return JSON.stringify([kind, id])
}
