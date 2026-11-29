import type { DiffFileStatus, DiffLineOrigin, DiffTarget } from '@/types/generated/bindings'

export const DIFF_COPY = {
  heading: 'Diff',
  target: 'Compare',
  workdirToIndex: 'Working tree to index',
  indexToHead: 'Index to HEAD',
  treeToTree: 'Commit to commit',
  emptyTreeToTree: 'Empty tree to commit',
  treeToWorkdir: 'Commit to working tree',
  oldSha: 'Old commit SHA',
  newSha: 'New commit SHA',
  oldRef: 'Old ref',
  newRef: 'New ref',
  chooseRef: 'Choose a ref',
  load: 'Load diff',
  loadingFile: 'Loading diff file…',
  idle: 'Choose a comparison and load its diff.',
  error: 'Unable to load diff',
  empty: 'No changes in this comparison.',
  binary: 'Binary file — text diff unavailable.',
  noHunks: 'No text hunks for this file.',
  noRepository: 'Open a repository before loading a diff.',
  invalidTarget: 'Enter both commit SHAs to compare commits.',
  compareUnavailable: 'Commit history positions are unavailable for this comparison.',
  oldPath: 'Old path',
  newPath: 'New path',
  oldLine: 'Old line',
  newLine: 'New line',
  statuses: {
    added: 'Added', modified: 'Modified', deleted: 'Deleted', renamed: 'Renamed', copied: 'Copied', typeChanged: 'Type changed',
  } satisfies Record<DiffFileStatus, string>,
  origins: { context: 'Context', addition: 'Added', deletion: 'Deleted' } satisfies Record<DiffLineOrigin, string>,
} as const

export const DIFF_TARGET_KINDS = ['workdirToIndex', 'indexToHead', 'treeToTree'] as const satisfies readonly DiffTarget['kind'][]
export const DIFF_ORIGINS = {
  context: { marker: ' ', classes: 'text-tx' },
  addition: { marker: '+', classes: 'bg-diff-addition-bg text-diff-addition' },
  deletion: { marker: '−', classes: 'bg-diff-deletion-bg text-diff-deletion' },
} as const satisfies Record<DiffLineOrigin, { marker: string; classes: string }>

export const MAX_BYTE = 255
export const MAX_LINE_NUMBER = 4_294_967_295
