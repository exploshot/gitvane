export const VIEW_STATE_SAVE_DELAY_MS = 400
export const VIEW_STATE_FAILURE_IDENTITY = {
  kind: 'workspace-restore',
  key: (kind: 'save' | 'restore', path: string) => `workspace-view:${kind}:${path}`,
} as const
export const VIEW_STATE_NOTICE_IDENTITY = {
  key: (sequence: number) => `workspace-view:${sequence}:notice`,
} as const
export const VIEW_STATE_REMOTE_CACHE_MAX_ENTRIES = 32
export const VIEW_STATE_MAX_UNSIGNED = 4_294_967_295
export const VIEW_STATE_RENDER_FRAMES = 180
export const VIEW_STATE_RENDER_TIMEOUT_MS = 5_000
export const VIEW_STATE_RESTORE_READY_TIMEOUT_MS = 5_000
const VIEW_STATE_INDEXED_GRAPH_SELECTOR = '[data-ui="indexed-history-scroll"]'
export const VIEW_STATE_SELECTORS = { retry: '[data-ui="repo.view-state.retry"]', indexedGraph: VIEW_STATE_INDEXED_GRAPH_SELECTOR, graph: `${VIEW_STATE_INDEXED_GRAPH_SELECTOR}, [data-ui="history-scroll"]`, diff: '[data-ui="repo.diff"] .diff-viewport', preparing: '[data-ui="repo.diff"] .diff-viewport[aria-busy="true"]' } as const
export const VIEW_STATE_COPY = {
  restoreFailed: 'Could not restore the saved workspace view.',
  recovered: 'The saved workspace view needed repair and was restored where possible.',
  saveFailed: 'Could not save the workspace view.', invalid: 'The saved workspace view is invalid.',
  missing: 'Some saved selections are no longer available and were not restored.',
  commitUnavailable: (sha: string) => `Saved commit ${sha} no longer exists in this repository.`,
  commitLookupFailed: (sha: string) => `Could not look up saved commit ${sha}.`,
  fileUnavailable: (path: string) => `Saved file “${path}” is not in the current comparison.`,
  comparisonUnavailable: 'The saved comparison could not be loaded.',
  worktreeUnavailable: (path: string) => `The saved worktree selection “${path}” could not be restored.`,
  retry: 'Retry view storage',
  errorCode: 'Error code', noErrorDetails: 'No error details were returned.',
} as const
