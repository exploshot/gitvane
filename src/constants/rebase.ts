import type { RebaseAction } from '@/types/generated/bindings'

export const REBASE_ACTION_LABELS = {
  pick: 'Pick', reword: 'Reword', edit: 'Edit', squash: 'Squash', fixup: 'Fixup', drop: 'Drop',
} as const satisfies Record<RebaseAction, string>

export const REBASE_ACTIONS = Object.keys(REBASE_ACTION_LABELS) as RebaseAction[]
export const REBASE_MOVE = { up: -1, down: 1 } as const
export const REBASE_COPY = {
  heading: 'Interactive rebase',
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
  noAbort: 'Abort and sequencer cleanup are not available yet (NGG-36).',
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
} as const
