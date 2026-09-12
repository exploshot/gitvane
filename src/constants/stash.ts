export const STASH_COPY = {
  heading: 'Stashes',
  preview: 'Stash changes',
  trackedChanges: 'Tracked files',
  untrackedChanges: 'Untracked files',
  countUnknown: '—',
  loading: 'Loading stashes…',
  empty: 'No stashes',
  stashChanges: 'Stash changes',
  messageLabel: 'Message (optional)',
  includeUntrackedLabel: 'Include untracked files',
  submit: 'Stash changes',
  apply: 'Apply',
  pop: 'Pop',
  drop: 'Drop',
  dropConfirm: 'Drop this stash?',
  dropConfirmYes: 'Yes, drop it',
  dropConfirmCancel: 'Cancel',
  noBranch: 'detached',
  noMessage: '(no message)',
  entryMoved: 'This stash changed since it was listed. The list has been refreshed — try again.',
} as const

export const STASH_LIST_JOB_PREFIX = 'stash-list-'
export const STASH_FIRST_JOB_SEQUENCE = 0
export const STASH_JOB_SEQUENCE_STEP = 1

// see NGG-296: best-effort match on StashMutationRefusal::EntryMoved's
// Display text; IpcErrorCode has no discriminant for stash refusals.
export const STASH_ENTRY_MOVED_MESSAGE_FRAGMENT = 'moved: expected'
