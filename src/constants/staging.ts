import type { HunkLineSelection } from '@/types/generated/bindings'

export const STAGING_COPY = {
  stage: 'Stage',
  unstage: 'Unstage',
  stageAll: 'Stage All Changes',
  unstageAll: 'Unstage All Changes',
  discard: 'Discard hunk',
  cancel: 'Cancel',
  confirm: 'Permanently discard hunk',
  warning: 'This destroys uncommitted work and cannot be undone here.',
  invalid: 'The staging item is unavailable or has changed. Refresh and try again.',
  failed: 'The staging operation failed.',
} as const

export type StagingVerb = 'stage' | 'unstage'

export interface DiscardConfirmation {
  id: string
  path: string
  header: string
  repoPath: string
  generation: number
  lines: HunkLineSelection
}

export function stagingKey(kind: 'file' | 'hunk' | 'source', id: string): string {
  return JSON.stringify([kind, id])
}
