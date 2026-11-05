import { invoke } from '@tauri-apps/api/core'
import type { TrackerIssueOutcome } from '@/types/generated/bindings'

export function getIssueTrackerPreview(repoPath: string, connectionId: string, issueId: string, signal: AbortSignal, refresh = false) {
  if (signal.aborted) return Promise.reject(signal.reason)
  const requestId = crypto.randomUUID()
  const cancel = () => { void cancelIssueTrackerPreview(requestId).catch(() => undefined) }
  signal.addEventListener('abort', cancel, { once: true })
  return invoke<TrackerIssueOutcome>('get_cancellable_issue_tracker_preview', { repoPath, connectionId, issueId, requestId, refresh })
    .then(data => ({ status: 'ok' as const, data }))
}

export function warmIssueTrackerPreviews(repoPath: string, connectionId: string, issueIds: string[], requestId: string): Promise<TrackerIssueOutcome[]> {
  return invoke<TrackerIssueOutcome[]>('warm_issue_tracker_previews', { repoPath, connectionId, issueIds, requestId })
}

export function cancelIssueTrackerPreview(requestId: string): Promise<void> {
  return invoke<void>('cancel_issue_tracker_preview', { requestId })
}
