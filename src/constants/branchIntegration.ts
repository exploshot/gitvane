export const BRANCH_INTEGRATION_COPY = {
  title: (source: string, target: string) => `Integrate ${source} into ${target}`,
  resultTitle: 'Branch integration result',
  fastForward: 'Fast-forward',
  merge: 'Merge',
  rebase: 'Rebase onto',
  fastForwardUnavailable: 'Target is not a strict ancestor of the dragged branch.',
  sourceMoved: 'The source branch changed after the drag began. Start the drag again.',
  targetUnavailable: 'This branch cannot accept the drop.',
  previewFailed: 'Could not inspect branch targets.',
  operationFailed: 'Could not integrate these branches.',
  cancel: 'Cancel',
  confirm: 'Run operation',
  moved: (count: number) => `${count} commits will move`,
  applied: (operation: string, count: number, branch: string) => `${operation} completed on ${branch}; ${count} commits moved.`,
  undo: (reference: string, oid: string) => `Undo: inspect ${reference} in the reflog, then restore ${oid}.`,
  conflicted: (path: string) => `Conflicts need resolution in ${path}.`,
  inspectConflicts: 'Open conflict resolution',
  continueRebase: 'Continue rebase after resolving conflicts',
  dismiss: 'Dismiss',
} as const

export const BRANCH_INTEGRATION_OPERATIONS = ['fastForward', 'merge', 'rebase'] as const
export const BRANCH_DRAG_MIME = 'text/plain'
export const BRANCH_DRAG_MARKER = 'GitVane branch'
