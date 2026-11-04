export const CHERRY_PICK_MAX_PARENT_COUNT = 1

export const CHERRY_PICK_COPY = {
  stopped: 'Cherry-pick stopped',
  skip: 'Skip commit',
  mergeUnsupported: 'Cherry-picking a merge commit requires a mainline parent and is not available yet.',
  failed: 'Cherry-pick failed.',
  refreshFailed: 'Could not refresh the repository after cherry-pick.',
  recoveryFailed: 'Could not check for an interrupted cherry-pick.',
  invalidRecovery: 'The cherry-pick recovery response is invalid.',
  actions: {
    pick: 'Cherry-picking commits',
    continue: 'Continuing cherry-pick',
    abort: 'Aborting cherry-pick',
    skip: 'Skipping cherry-picked commit',
  },
} as const

export type CherryPickAction = keyof typeof CHERRY_PICK_COPY.actions
