import type { GitVaneTool, IpcAgentToolingRefusal, ToolApprovalScope, ToolDecision, ToolDecisionSource } from '@/types/generated/bindings'

export const AGENT_TOOLING_MAX_TIMEOUT_MS = 2_147_483_647

export const AGENT_TOOLING_SCOPE_OPTIONS: readonly ToolApprovalScope[] = ['global', 'per_repository', 'per_run']

export const AGENT_TOOLING_REFUSAL_COPY: Record<IpcAgentToolingRefusal, string> = {
  denied: 'Tool access was denied.',
  staleGrant: 'The tool grant is stale. Refresh and approve again.',
  timedOut: 'The tool request timed out.',
  cancelled: 'The tool request was cancelled.',
  rejectedResult: 'The tool result was rejected.',
  pathRejected: 'The requested path was rejected.',
  modelRejected: 'The model request was rejected.',
  modelUnavailable: 'The model is unavailable.',
  limitExceeded: 'The tool request exceeded a limit.',
  protocolRejected: 'The tool protocol response was rejected.',
  streamRejected: 'The tool stream was rejected.',
  serverActivationRejected: 'Server activation was rejected.',
  serverLaunchRejected: 'The tool server could not be launched.',
}

export interface AgentToolingFailure {
  message: string
  refusal: IpcAgentToolingRefusal | null
}

export function agentToolingFailureLabel(failure: AgentToolingFailure): string {
  return failure.refusal === null ? failure.message : AGENT_TOOLING_REFUSAL_COPY[failure.refusal]
}

export const AGENT_TOOLING_COPY = {
  title: 'Agent tooling',
  selectRun: 'Inspect tooling',
  noRun: 'Select a run to inspect its tool grants and call audit.',
  loading: 'Loading tooling…',
  failed: 'Tooling could not be loaded.',
  retry: 'Retry',
  scope: 'Approval scope',
  scopeOptions: { global: 'Global', per_repository: 'Per repository', per_run: 'Per run' } satisfies Record<ToolApprovalScope, string>,
  scopeUnavailable: 'Approval scope unavailable',
  grant: 'Run tool grant',
  previewUnavailable: 'Grant preview unavailable',
  preview: 'Refresh preview',
  server: 'Server',
  configurationDigest: 'Configuration digest',
  fence: 'Run fence',
  role: 'Role',
  approve: 'Approve selected tools',
  grantCurrent: 'Grant issued for this configuration',
  grantStale: 'Grant is stale; refresh and approve again.',
  grantExpired: 'Grant expired; approve again.',
  grantUnavailable: 'No grant issued in this session.',
  grantExpires: 'Expires',
  noAllowedTools: 'No tools are allowed by repository policy.',
  tools: {
    repository_status: 'Repository status', commit_diff: 'Commit diff', review_suggestion_draft: 'Review suggestion draft',
    commit_proposal: 'Commit proposal', conflict_proposal: 'Conflict proposal',
  } satisfies Record<GitVaneTool, string>,
  allowed: 'Allowed by repository policy',
  denied: 'Denied',
  attempted: 'Attempted',
  authorizationFailed: 'Authorization failed',
  decisionSources: {
    broker: 'Broker', role: 'Role', repositoryPolicy: 'Repository policy', userApproval: 'User approval',
    runFence: 'Run fence', validation: 'Validation',
  } satisfies Record<ToolDecisionSource, string>,
  activation: 'MCP server activation',
  activationDetail: 'Activate configured servers or deactivate a recorded activation. A changed definition needs a new activation.',
  serverId: 'Server ID',
  selectServer: 'Select a server',
  noServers: 'No configured tool servers are available.',
  orphanedActivations: 'Activations without a configured server',
  orphanedActive: 'Recorded active; server no longer configured',
  orphanedInactive: 'Recorded inactive; server no longer configured',
  definitionDigest: 'Definition SHA-256',
  recordedDefinitionDigest: 'Last accepted definition SHA-256',
  activate: 'Activate',
  deactivate: 'Deactivate',
  activationCurrent: 'Active for this definition',
  activationInactive: 'Server deactivated for this definition',
  activationStale: 'Definition changed; activate this digest again.',
  activationUnknown: 'No activation recorded.',
  audit: 'Tool call audit',
  auditEmpty: 'No tool calls recorded for this run.',
  auditRefresh: 'Refresh calls',
  auditUnavailable: 'Call audit unavailable',
  argumentsHidden: 'Raw arguments and results are never shown.',
  argumentDigest: 'Argument SHA-256',
  resultDigest: 'Result SHA-256',
  noResult: 'No result digest',
  elapsed: 'Elapsed (ms)',
  proposal: 'Proposal previews',
  proposalDetail: 'Review a proposal draft in its dedicated preview before applying it. Tool approval only grants access to draft creation.',
  proposalUnavailable: 'Proposal preview is not available from this panel.',
} as const

export function toolDecisionLabel(decision: ToolDecision): string {
  if (decision === 'allowed') return AGENT_TOOLING_COPY.allowed
  if (decision === 'attempted') return AGENT_TOOLING_COPY.attempted
  if (decision === 'authorizationFailed') return AGENT_TOOLING_COPY.authorizationFailed
  return `${AGENT_TOOLING_COPY.denied}: ${AGENT_TOOLING_COPY.decisionSources[decision.denied.source]}`
}
