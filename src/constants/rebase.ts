import type { RebaseAction, RebaseRecoveryPhase, RebaseRecoveryUnavailableReason } from '@/types/generated/bindings'

export const REBASE_RECOVERY_PHASES = {
  replay: 'Ready to resume', applying: 'Interrupted application — inspect first',
  committing: 'Commit checkpoint', conflict: 'Conflicts require resolution',
  edit: 'Paused for edits', publishing: 'Publication recovery — no rollback',
  aborted: 'Aborted — sequencer retained',
} as const satisfies Record<RebaseRecoveryPhase, string>

export const REBASE_RECOVERY_UNAVAILABLE_REASONS = {
  abandonedIncomplete: 'Sequencer creation was interrupted',
  registrationInvalid: 'Journal entry is invalid', sessionUnreadable: 'Session files cannot be read',
  sessionForeign: 'Session belongs to another repository',
  sessionNotPaused: 'Session is not in a resumable pause',
  sequencerDamaged: 'Sequencer marker is damaged',
} as const satisfies Record<RebaseRecoveryUnavailableReason, string>

export const REBASE_ACTION_LABELS = {
  pick: 'Pick', reword: 'Reword', edit: 'Edit', squash: 'Squash', fixup: 'Fixup', drop: 'Drop',
} as const satisfies Record<RebaseAction, string>

export const REBASE_ACTIONS = Object.keys(REBASE_ACTION_LABELS) as RebaseAction[]
export const REBASE_MOVE = { up: -1, down: 1 } as const
export const REBASE_STEP_PAGE_SIZE = 50
export const REBASE_RANGE_CONTAINS_MERGE_CODE = 'rebase_range_contains_merge'
export const REBASE_COPY = {
  heading: 'Interactive rebase',
  rangeContainsMerge: 'Interactive rebase cannot replay a range that contains a merge commit. Choose a starting commit above the merge.',
  idle: 'Open a repository to prepare a rebase.',
  upstream: 'Upstream commit OID',
  head: 'Head commit OID',
  build: 'Prepare plan',
  execute: 'Validate and execute rebase',
  continue: 'Continue rebase',
  busy: 'Rebase operation in progress…',
  paused: 'Rebase paused — action required',
  completed: 'Rebase completed',
  stopped: 'Stopped commit',
  next: 'Next step index (zero-based)',
  applied: 'Applied steps',
  sequencerHead: 'Sequencer head',
  sequencerPath: 'Sequencer working directory',
  instructions: 'Make and stage your edits in the sequencer working directory, then continue.',
  recoveries: 'Retained rebases',
  discover: 'Refresh retained rebases',
  discovering: 'Checking retained rebases…',
  noRecoveries: 'No retained rebases were found for this repository.',
  inspectRecovery: 'Inspect retained rebase',
  recoveryDetail: 'Recovery state',
  abort: 'Abort rebase and retain edits',
  abortWarning: 'This stops the retained rebase. Source files, branches and sequencer edits are preserved. It does not roll back published changes or delete the sequencer directory.',
  confirmAbort: 'Confirm abort',
  cancelAbort: 'Keep rebase',
  aborted: 'Rebase aborted — edits retained',
  closeRecovery: 'Prepare another rebase',
  uncertain: 'Execution failed. Inspect the error and retained sequencer before further action. Starting another rebase is disabled for this session.',
  action: 'Action',
  message: 'Replacement commit message',
  unavailable: 'Commit message unavailable in the loaded graph.',
  up: 'Move earlier',
  down: 'Move later',
  group: 'Combines into commit',
  missingGroup: 'Requires a preceding kept commit; move this step or change its action.',
  dropped: 'Removed from resulting history',
  empty: 'The plan contains no steps.',
  invalid: 'Invalid rebase response or editor state.',
  failed: 'The rebase IPC request failed.',
  unavailableRepository: 'Wait for the repository to finish loading.',
  previousSteps: 'Previous steps',
  nextSteps: 'Next steps',
} as const
