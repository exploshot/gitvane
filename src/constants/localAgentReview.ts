import type { AgentReviewUnavailable, LocalAgentReviewReport, LocalAgentSuggestion } from '@/api/localAgentReview'
import type { DiffFile, DiffLine } from '@/types/generated/bindings'

export function pendingAgentSuggestionsForLine(
  reports: readonly LocalAgentReviewReport[], revisionOid: string | null, file: DiffFile | null, line: DiffLine,
): LocalAgentSuggestion[] {
  if (revisionOid === null || file === null) return []
  return reports.filter(report => report.sourceRevisionOid === revisionOid).flatMap(report => report.suggestions).filter(suggestion =>
    suggestion.state === 'pending' && suggestion.sourceRevisionOid === revisionOid
    && (suggestion.side === 'old'
      ? suggestion.filePath === file.oldPath && suggestion.line === line.oldLineno
      : suggestion.filePath === file.newPath && suggestion.line === line.newLineno))
}

export const LOCAL_AGENT_REVIEW_COPY = {
  tab: 'Agent review',
  start: 'Review with agent',
  running: 'Local checks and agent review are running in isolated VMs.',
  pending: 'Pending agent suggestions',
  inlineMarker: 'Agent suggestion on this line',
  marker: '●',
  noReports: 'No agent review has been run for this local pull request.',
  capabilityUnavailable: 'Agent review is unavailable until the isolated runtime and MCP host are configured.',
  noSuggestions: 'The agent submitted no inline suggestions.',
  accept: 'Accept suggestion',
  reject: 'Reject suggestion',
  accepted: 'Accepted',
  rejected: 'Rejected',
  stale: 'This suggestion belongs to an older revision. Refresh or run a new review.',
  apiAudit: 'API break audit (unverified agent notes)',
  dependencyAudit: 'Dependency audit (mirror status unknown)',
  replacement: 'Suggested replacement',
  checkNotice: 'Local check badges are authoritative; agent notes do not change check status.',
  unavailable: {
    repositoryUnavailable: 'The repository is unavailable.',
    worktreeUnavailable: 'The worktree is unavailable.',
    pullRequestUnavailable: 'This local pull request is unavailable.',
    revisionChanged: 'The local pull request changed. Refresh before reviewing.',
    runtimeUnavailable: 'Agent review is unavailable because the isolated runtime did not complete.',
    malformedOutput: 'The agent returned invalid review data.',
    diffUnavailable: 'The staged diff is unavailable or too large for agent review.',
    suggestionUnavailable: 'This suggestion is no longer pending.',
    storageUnavailable: 'Saved agent reviews are unavailable.',
  } satisfies Record<AgentReviewUnavailable, string>,
} as const

export const LOCAL_AGENT_SUGGESTION_STATE_COPY = {
  pending: LOCAL_AGENT_REVIEW_COPY.pending,
  accepted: LOCAL_AGENT_REVIEW_COPY.accepted,
  rejected: LOCAL_AGENT_REVIEW_COPY.rejected,
  stale: LOCAL_AGENT_REVIEW_COPY.stale,
} satisfies Record<LocalAgentSuggestion['state'], string>
