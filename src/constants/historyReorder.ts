export const HISTORY_REORDER_COPY = {
  checking: 'Checking which commits can be reordered…',
  holdControl: 'Hold Ctrl while dragging a commit to reorder it.',
  noUpstream: 'Set an upstream branch before reordering commits.',
  behind: 'Update this branch from its upstream before reordering commits.',
  noRange: 'There are no unpublished commits to reorder.',
  published: 'This commit is already on a remote branch and cannot be reordered.',
  boundary: 'Only commits above the upstream boundary can be reordered.',
  unavailable: 'Commit history is still loading.',
  recovery: 'Resolve or abort the retained rebase before reordering commits.',
  draft: 'Finish or discard the open rebase plan before reordering commits.',
  invalid: 'The reordered plan is no longer valid.',
  failed: 'Commit reorder failed. Inspect the retained rebase before trying again.',
  drop: 'Drop to reorder commits',
  keyboard: 'Keyboard fallback: open Interactive rebase and use Move earlier or Move later.',
} as const

export const HISTORY_REORDER_DRAG_DATA = 'text/plain'
export const HISTORY_REORDER_TOP_HALF = 0.5
