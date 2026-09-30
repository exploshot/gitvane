export const VIEW_STATE_SAVE_DELAY_MS = 400
export const VIEW_STATE_MAX_UNSIGNED = 4_294_967_295
export const VIEW_STATE_RENDER_FRAMES = 180
export const VIEW_STATE_SELECTORS = { retry: '[data-ui="repo.view-state.retry"]', expansionToggle: '[data-ui^="explorer-"][data-ui$=".toggle"], [data-ui="saved-pr-views.toggle"], [data-ui="explorer-folder"], [data-ui="explorer-remote-toggle"]', explorerTree: '[data-ui="explorer-tree"]', graph: '[data-ui="indexed-history-scroll"], [data-ui="history-scroll"]', diff: '[data-ui="repo.diff"] .diff-viewport', preparing: '[data-ui="repo.diff"] .diff-preparing' } as const
export const VIEW_STATE_EXPANSION_NAVIGATION_KEYS = ['ArrowLeft', 'ArrowRight'] as const
export const VIEW_STATE_COPY = {
  restoring: 'Restoring workspace view…', restoreFailed: 'Could not restore the saved workspace view.',
  saveFailed: 'Could not save the workspace view.', invalid: 'The saved workspace view is invalid.',
  missing: 'Some saved selections are no longer available and were not restored.',
  commitNotLoaded: (sha: string) => `Saved commit ${sha} is not in the loaded history yet.`,
  fileUnavailable: (path: string) => `Saved file “${path}” is not in the current comparison.`,
  comparisonUnavailable: 'The saved comparison could not be loaded.',
  worktreeUnavailable: (path: string) => `The saved worktree selection “${path}” could not be restored.`,
  retry: 'Retry view storage',
  errorCode: 'Error code', noErrorDetails: 'No error details were returned.',
} as const
