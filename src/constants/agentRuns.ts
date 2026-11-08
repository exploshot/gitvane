import type { AgentRun } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const AGENT_RUN_PAGE_LIMIT = 100
export const AGENT_RUN_MESSAGE_IDENTITY = {
  historyLoad: (repository: string | null, runId: string) => JSON.stringify(['agent-run-history', repository, runId]),
  history: (repository: string | null, runId: string, failure: string) =>
    JSON.stringify(['agent-run-history', repository, runId, failure]),
  pool: (runId: string) => JSON.stringify(['agent-model-pool', runId]),
  worktree: (runId: string) => JSON.stringify(['agent-run-worktree', runId]),
} as const
export const AGENT_RUN_ALREADY_ADMITTED_CODE = 'agent_run_already_admitted'
export const AGENT_HISTORY_CHUNK_MAX_BYTES = 64 * 1024
export const AGENT_HISTORY_MAX_ARTIFACT_BYTES = 8 * 1024 * 1024
export const AGENT_LOG_ARTIFACT_KIND = 'log'
export const AGENT_RUN_OUTPUT_ARTIFACT_KIND_PREFIX = 'run-output-'
export const AGENT_EGRESS_DENIAL_ARTIFACT_KIND = 'egress-denied'
export const AGENT_EGRESS_DENIAL_MAX_BYTES = 512
export const AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX = 32
export const AGENT_EGRESS_ALLOWED_PER_RUN_MAX = 32
export const AGENT_EGRESS_ALLOWED_STATUS_MIN = 100
export const AGENT_EGRESS_ALLOWED_STATUS_MAX = 599
export const AGENT_EGRESS_HOST_MAX_BYTES = 253
export const AGENT_EGRESS_PORT_MAX = 65_535
export const AGENT_EGRESS_HOST_PATTERN = /^(?:<invalid>|[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*|\[[0-9A-Fa-f:.]+\]|[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*)$/
export const AGENT_EGRESS_INVALID_HOST = '<invalid>'
export const AGENT_EGRESS_DOMAIN_PATTERN = /^[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)*$/
export const AGENT_EGRESS_IP_BRACKETS_PATTERN = /^\[+|\]+$/g
export const AGENT_EGRESS_IPV4_PATTERN = /^[0-9]+(?:\.[0-9]+){3}$/
export const AGENT_EGRESS_IPV6_CHARACTERS_PATTERN = /^[0-9A-Fa-f:.]+$/
export const AGENT_EGRESS_HOST_URL_PREFIX = 'http://'
export const AGENT_EGRESS_DENIAL_COPY = {
  title: 'Egress denied',
  unavailable: 'Egress denial details unavailable.',
  count: (count: number) => `${count} denied`,
  overflow: (count: number) => `${count} further denials used the overflow counter.`,
  reasons: {
    hostNotAllowed: 'Host not allowed',
    hostApprovalRequired: 'Host approval required',
    flowLimit: 'Egress flow limit reached',
    socketStalled: 'Egress socket stalled',
    resolutionTimedOut: 'DNS resolution timed out',
    addressForbidden: 'Address forbidden',
    invalidRequest: 'Invalid request',
    redirectNotAllowed: 'Redirect not allowed',
    resolutionChanged: 'DNS resolution changed',
    credentialUnavailable: 'Credential unavailable',
    transportFailed: 'Transport failed',
  },
} as const
export const AGENT_HISTORY_DOWNLOAD_URL_LIFETIME_MS = 60_000
export const AGENT_POOL_OBSERVABILITY_REFRESH_MS = 15_000
export const AGENT_HISTORY_INVALID_CURSOR = 'Invalid agent history cursor or limit'
export const AGENT_HISTORY_INVALID_RESPONSE = 'Invalid agent history response'
export const AGENT_HISTORY_INVALID_ARTIFACT = 'Invalid artifact read'
export const AGENT_HISTORY_INVALID_ARTIFACT_RESPONSE = 'Invalid artifact response'
export const AGENT_HISTORY_WORKTREE_AVAILABILITY = ['none', 'available', 'removed', 'missing', 'unavailable'] as const
export const AGENT_AUTHOR_TASK_PREFIX = 'author:'
export const AGENT_AUTHOR_REVISION_PREFIX = 'local-pr:'
export const AGENT_AUTHOR_RUN_ID_PATTERN = /-/g
export const AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES = 65_536
export const AGENT_AUTHOR_ARTIFACT_OID_PATTERN = /^(?:[0-9a-fA-F]{40}|[0-9a-fA-F]{64})$/
export const AGENT_AUTHOR_ARTIFACT_RUN_ID_PATTERN = /^[0-9a-f]{32}$/
export function hasAgentAuthorArtifactControl(value: string): boolean {
  return [...value].some(character => {
    const code = character.charCodeAt(0)
    return code <= 31 || code === 127
  })
}
export const AGENT_AUTHOR_ARTIFACT_UNAVAILABLE_REASONS = [
  'WorktreeMissing', 'WorktreeChanged', 'RepositoryUnavailable',
] as const

export const AGENT_RUN_GROUPS = ['queued', 'waiting', 'running', 'idle', 'paused', 'completed', 'failed', 'cancelled', 'blocked'] as const
export type AgentRunGroup = typeof AGENT_RUN_GROUPS[number]
export const AGENT_RAIL_GROUPS = ['running', 'waiting', 'failed', 'blocked', 'queued', 'idle', 'paused', 'completed', 'cancelled'] as const
export const AGENT_WORKSPACE_SURFACES = ['workbench', 'map', 'metrics', 'flows'] as const
export type AgentWorkspaceSurface = typeof AGENT_WORKSPACE_SURFACES[number]
export const AGENT_DETAIL_TABS = ['overview', 'timeline', 'events', 'messages', 'tools'] as const
export const AGENT_RUN_SHORT_ID_LENGTH = 8
export const AGENT_CONSOLE_TABS = ['output', 'commands', 'raw'] as const
export const AGENT_MAP_LAYOUT = {
  rootId: 'orchestrator', runPrefix: 'run:', flowPrefix: 'flow:', worktreePrefix: 'worktree:', outputPort: 'out',
  rootX: 48, rootY: 64, flowX: 292, runX: 292, groupedRunX: 536,
  rowGap: 116, shortId: AGENT_RUN_SHORT_ID_LENGTH, runningOrder: 0, reviewOrder: 1, queuedOrder: 2,
} as const
export const AGENT_MAP_LINK_LIMIT = 100
export const AGENT_MAP_COPY = {
  orchestrator: 'Internal orchestrator',
  orchestratorSubtitle: 'orchestrator · repository',
  orchestratorIcon: 'agents',
  runIcon: 'agent',
  flowIcon: 'flow',
  flowExecution: 'Flow execution',
  output: 'Runs',
  providerUnavailable: 'Provider unavailable',
  ticketUnavailable: 'Ticket unavailable',
  currentStep: 'Current step',
  latestEvent: 'Latest event',
  latestLoadedEvent: 'Latest loaded event',
  worktree: 'Worktree',
  target: 'Target',
  unavailableWorktree: 'Worktree unavailable',
  running: 'Running',
  awaitingReview: 'Awaiting review',
  queued: 'Queued',
  emptyTitle: 'Give your agents a direction',
  emptyDetail: 'Start an agent task or build a flow to see work move across the map.',
  startFlow: 'Start a flow',
  leaseHolder: 'Lease holder',
  repositoryConflict: 'Waiting for repository run',
  noLease: 'No lease reported',
  noActivity: 'No recorded activity',
  selectNode: 'Select an agent to inspect its activity.',
} as const
export const AGENT_METRICS_DAY_LIMIT = 7
export const AGENT_STATS_USD_MICROS = 1_000_000
export const AGENT_STATS_USD_FRACTION_DIGITS = 6
export const AGENT_STATS_PERCENT = 100
export const AGENT_DATE_KEY_LENGTH = 10

export const AGENT_WORKBENCH_COPY = {
  newTask: 'New agent task',
  workspaceAgents: 'Workspace agents',
  searchRuns: 'Search runs',
  noMatches: 'No matching agent runs.',
  selectRun: 'Select a run to inspect its activity.',
  runningCount: 'running',
  queuedCount: 'queued',
  attention: 'Attention required',
  runKinds: { localTask: 'Local task', author: 'Agent as author', reviewer: 'Review', conflict: 'Conflict resolution', userLayerBuild: 'User layer build · unverified' },
  runTitle: (kind: string, shortId: string) => `${kind} · ${shortId}`,
  detailTabs: { overview: 'Overview', timeline: 'Timeline', events: 'All events', messages: 'Messages', tools: 'Tools & audit' },
  consoleTabs: { output: 'Output', commands: 'Commands', raw: 'Raw log' },
  provider: 'Provider',
  ticket: 'Ticket / task',
  role: 'Role',
  autopilot: 'Autopilot',
  isolation: 'Isolation',
  osSandboxIsolation: 'OS sandbox · weaker isolation',
  userLayerDisclaimer: 'User built or modified guest images are unsupported and unverified.',
  userLayerIncompatible: 'The active user layer was built against another base image revision. Rebuild it before starting an agent run.',
  userLayerAttached: (name: string, digest: string) => `Attached user layer: ${name} · ${digest}`,
  currentStep: 'Current step',
  currentStepLoaded: 'Latest loaded step',
  unknown: 'Unavailable',
  latestUpdate: 'Latest agent update',
  noUpdate: 'No step has been recorded yet.',
  noUpdateLoaded: 'No step in loaded history yet.',
  partialSteps: (count: number) => `Showing first ${pluralize(count, 'recorded step')}; more history is available.`,
  partialArtifacts: (count: number) => `Showing first ${pluralize(count, 'recorded artifact')}; more history is available.`,
  openWorktree: 'Open worktree',
  noWorktree: 'No available worktree',
  worktreeOpenFailed: 'The worktree could not be opened.',
  viewFlow: 'View flow execution',
  logUnavailable: 'Recorded log unavailable for this run.',
  noRecordedLog: 'No log was recorded for this run.',
  logPartial: 'Recorded log is incomplete while more history is available.',
  noRecordedLines: 'No recorded log lines.',
  commandsUnavailable: 'Recorded commands unavailable for this run.',
  noMatchingLines: 'No matching lines.',
  filterLog: 'Filter recorded lines',
  source: 'Recorded log',
  sourceScope: 'Recorded log artifacts for this run.',
  ownership: 'Worktree ownership',
  ownershipEmpty: 'No worktrees reported.',
  mapTitle: 'Orchestration map',
  mapInspector: 'Agent inspector',
  openWorkbench: 'Open in Workbench',
  metricsTitle: 'Execution health',
  typeStatistics: 'Runs by agent type',
  runsLabel: 'runs',
  successRate: 'Success',
  averageDuration: 'Average duration',
  reportedCost: 'Reported cost',
  costUnavailable: 'Amount not reported',
  reportedAmountRuns: 'runs reported an amount',
  tokensUnavailable: 'Not reported',
  reportedUsageRuns: 'runs reported usage',
  inputTokens: 'Input tokens',
  outputTokens: 'Output tokens',
  cachedInputTokens: 'Cached input tokens',
  cacheCreationInputTokens: 'Cache creation tokens',
  statsUnavailable: 'Agent run statistics are unavailable for this repository.',
  statsFailed: 'Agent run statistics could not be loaded.',
  statsEmpty: 'No agent runs have been recorded for this repository.',
  whereWorkRan: 'Where work ran',
  throughput: 'Run throughput',
  runsStartedPerDay: 'Runs started per day',
  runLedger: 'Run ledger',
  noRuns: 'No runs reported for this repository.',
  ticketUnavailable: 'Ticket unavailable',
} as const

export const AGENT_WORKSPACE_COPY = {
  flowExecution: 'Flow execution',
  target: 'Target',
  title: 'Agent workspace',
  workspaceReceipts: 'Repository message receipts',
  workspaceReceiptsScope: 'Message receipts for this repository',
  receiptsLoading: 'Loading message receipts…',
  receiptsUnavailable: 'Message receipts unavailable',
  noReceipts: 'No message receipts for this repository.',
  returnToRepository: 'Return to repository',
  returnToPullRequests: 'Return to pull requests',
  repositoryUnavailable: (repositoryPath: string) => `Could not return to ${repositoryPath}: its repository tab is unavailable.`,
  surfaces: { workbench: 'Workbench', map: 'Map', metrics: 'Metrics', flows: 'Flows' },
  run: 'Run',
  repository: 'Repository',
  worktree: 'Worktree',
  lifecycle: 'Lifecycle',
  stepTimeline: 'Recorded steps',
  noWorktree: 'No worktree assigned',
  worktreeAvailability: {
    none: 'No worktree', available: 'Available', removed: 'Removed', missing: 'Missing', unavailable: 'Unavailable',
  },
  stepCount: 'Steps loaded',
  artifactCount: 'Artifacts loaded',
  artifactBytes: 'Artifact bytes loaded',
  recordedSpan: 'Recorded span',
  milliseconds: 'ms',
  completedSteps: 'Completed steps loaded',
  failedSteps: 'Failed steps loaded',
  moreRecords: 'More history is available.',
  selectedRunUnavailable: 'Selected run unavailable for this repository.',
  unavailable: 'Run history unavailable',
  failed: 'Run history could not be loaded.',
  loading: 'Loading run history…',
} as const

export function agentRunGroup(state: AgentRun['state'] | 'idle'): AgentRunGroup {
  switch (state) {
    case 'queued': return 'queued'
    case 'waitingForAccount': return 'waiting'
    case 'preparing':
    case 'running':
    case 'pausing': return 'running'
    case 'idle': return 'idle'
    case 'paused': return 'paused'
    case 'completed': return 'completed'
    case 'failed': return 'failed'
    case 'cancelling':
    case 'cancelled': return 'cancelled'
    case 'recoveryBlocked': return 'blocked'
  }
}

export const AGENT_RUN_COPY = {
  title: 'Agents',
  unavailable: 'Repository unavailable',
  unavailableDetail: 'Open an available repository to inspect agent runs.',
  authorization: 'Repository access has not been granted in this session.',
  loading: 'Loading agent runs…',
  failed: 'Agent runs could not be loaded.',
  retry: 'Retry',
  empty: 'No agent runs for this repository.',
  worktrees: 'Worktree ownership',
  worktreeUnavailable: 'Worktree unavailable',
  runFailed: 'Agent run failed',
  stagedBundleMismatch: 'Staged conflict bundle changed',
  modelRequired: 'Choose a model for this run or set a CLI default in Agent settings.',
  subscriptionRefreshFailed: 'The model account session expired. Sign in to this account again.',
  modelUnavailable: 'The selected model is unavailable for this agent CLI.',
  modelRejected: 'The selected model was rejected by the agent CLI.',
  toolDenied: 'The agent tool call was denied.',
  toolStaleGrant: 'The agent tool grant expired.',
  toolTimedOut: 'The agent tool call timed out.',
  toolCancelled: 'The agent tool call was cancelled.',
  toolResultRejected: 'The agent tool result was rejected.',
  toolPathRejected: 'The agent tool path was rejected.',
  toolLimitExceeded: 'The agent tool limit was exceeded.',
  toolProtocolRejected: 'The agent tool protocol was rejected.',
  toolStreamRejected: 'The agent tool stream was rejected.',
  toolServerActivationRejected: 'The agent tool server activation was rejected.',
  toolServerLaunchRejected: 'The agent tool server launch was rejected.',
  invalidRequest: 'The agent run request is invalid.',
  invalidRequestAt: (site: string) => `The agent run request is invalid at ${site}.`,
  validation: (reason: string) => `The agent run request is invalid: ${reason}`,
  outputUnread: 'Previous agent output is still unread.',
  runSourceUnavailable: 'Repository or worktree unavailable',
  worktreeChanged: 'The run worktree changed.',
  sessionUnavailable: 'CLI session unavailable',
  inboxDeliveryFailed: 'Inbox message could not be delivered to the agent.',
  inboxRelayExited: 'The agent inbox relay ended while the agent was still running.',
  agentCliExited: 'The agent CLI exited with code',
  inboxProtocolRejected: 'The agent inbox rejected an invalid protocol frame.',
  admission: 'The run was not admitted.',
  isolationUnavailable: 'Required isolation could not be established for this run.',
  leaseOccupied: 'The worktree is leased by another task.',
  leaseFenced: 'The run lost its worktree lease.',
  inboxRelayUnavailable: 'The agent inbox relay is unavailable.',
  userLayerBaseIncompatible: 'The user layer is incompatible with the base image.',
  runnerLost: 'The agent runner was lost.',
  parentFlowEnded: 'The parent flow ended. The agent worktree is retained for recovery.',
  runnerFailed: 'The agent runner failed.',
  runnerHostRejected: (phase: string, operation: string, predicate: string) =>
    `The host rejected the agent runner at ${phase}: ${operation} (${predicate}).`,
  runnerExitCode: (code: number) => `The agent runner exited with code ${code}.`,
  runnerStageFailed: (stage: string) => `The agent runner failed at ${stage}.`,
  outputInvalid: 'The agent output is invalid.',
  egressSocketStalled: 'An egress socket stalled.',
  limitAttemptsExhausted: 'Account limit retries were exhausted.',
  stopUnconfirmed: 'The agent did not confirm it stopped.',
  persistence: 'The run state could not be saved.',
  failureText: (stage: string, cause: string) => `${stage}: ${cause}`,
  environmentConfigurationInvalid: 'Agent environment configuration is invalid.',
  environmentConfigurationVersion: 'Agent environment configuration version is unsupported.',
  environmentRepositoryUnavailable: 'Agent environment repository is unavailable.',
  environmentSetupUnsupported: 'Agent environment setup command is unsupported.',
  environmentSetupFailed: 'Agent environment setup failed.',
  environmentSetupTimedOut: 'Agent environment setup timed out.',
  environmentNetworkUnavailable: 'Agent environment network policy could not be enforced.',
  environmentLayerUnavailable: 'Agent environment toolchain layer is unavailable.',
  environmentRestoreUnavailable: 'Agent environment snapshot restore is unavailable.',
  environmentOverlayUnavailable: 'Agent environment overlay could not be mounted.',
  noOwner: 'Unowned',
  history: 'Run history',
  openRun: 'Open agent run',
  historyLoading: 'Loading run history…',
  historyUnavailable: 'Run history unavailable',
  historyUnavailableDetail: 'This run is missing or cannot be opened.',
  historyFailed: 'Run history could not be loaded.',
  historyRetry: 'Retry history',
  steps: 'Steps',
  artifacts: 'Artifacts',
  noSteps: 'No recorded steps.',
  noArtifacts: 'No recorded artifacts.',
  moreHistory: 'Load more history',
  downloadArtifact: 'Download',
  downloadFailed: 'Artifact could not be downloaded.',
  worktreeRemoved: 'Worktree removed',
  worktreeMissing: 'Worktree missing',
  poolHistory: 'Model account pool',
  poolLoading: 'Loading account pool history…',
  poolUnavailable: 'Account pool history unavailable.',
  poolRetry: 'Retry account pool history',
  poolBindings: 'Account bindings',
  poolNoBindings: 'No account bindings recorded for this run.',
  poolBinding: 'Binding',
  poolLane: 'Lane',
  poolVendor: 'Vendor',
  poolModel: 'Model',
  poolVersion: 'Version',
  poolTaken: 'Taken',
  poolReleased: 'Released',
  poolActive: 'Active',
  poolUnknown: 'Unknown',
  poolLimitRecorded: 'Recorded limit',
  poolLimitOutcomes: { requeued: 'Requeued after limit', waitingForAccount: 'Waiting for an account after limit' },
  poolLimitSource: 'Source',
  poolReset: 'Reset',
  poolResetAbsent: 'Reset time unavailable',
  poolResetStated: 'Stated',
  poolResetEstimated: 'Estimated',
  poolLimitKinds: { rate: 'Rate limit', spendCap: 'Spend cap', quota: 'Quota', unknown: 'Unknown limit' },
  poolLanes: { subscriptionCli: 'Subscription CLI', apiKey: 'API key', localInference: 'Local inference' },
  poolAccounts: 'Account usage in current window',
  poolNoAccounts: 'No account usage recorded.',
  poolWindowStart: 'Window start',
  poolLeases: 'Leases',
  poolRateFailures: 'Rate',
  poolSpendCapFailures: 'Spend cap',
  poolQuotaFailures: 'Quota',
  poolUnknownFailures: 'Unknown failures',
  poolObservedReset: 'Observed reset',
  poolCapacity: 'Pool capacity over time',
  poolNoCapacity: 'No capacity samples recorded.',
  poolEligible: 'Eligible',
  poolCooling: 'Cooling',
  authorTitle: 'Agent as author',
  authorInstructions: 'Task instructions',
  authorCommitInstruction: 'Commit the completed change in this isolated worktree.',
  authorFeedbackInstruction: 'Address the human review feedback at',
  authorStart: 'Start author run',
  osSandboxFallbackWarning: 'This repository permits an OS sandbox fallback when a microVM is unavailable. OS sandbox isolation is weaker.',
  authorStarted: 'Author run started. A committed result will open a local pull request.',
  authorUnavailable: 'An available repository and checked out branch are required.',
  authorFailed: 'Starting the author run failed.',
  authorIsolationUnavailable: 'No agent isolation is available on this host.',
  authorInstructionsTooLong: 'Task instructions are too long.',
  authorTitleTooLong: 'The pull request title is too long.',
  publish: 'Open local pull request',
  publishTitle: 'Pull request title',
  publishFailed: 'The committed agent result is unavailable or the pull request changed.',
  publishUnavailable: 'The committed agent result is no longer available.',
  publishProjectionPending: 'The pull request was updated, but its review index could not be saved. Publish again to repair it.',
  invalidArtifact: 'The agent result could not be verified.',
  publishSucceeded: 'Local pull request opened or revised.',
  pause: 'Pause',
  resume: 'Resume',
  cancel: 'Cancel',
  waitingForAccount: 'Waiting for an account',
  checkInbox: 'Check inbox',
  resetAt: 'Next account reset',
  groups: {
    queued: 'Queued', waiting: 'Waiting', running: 'Running', idle: 'Waiting for inbox', paused: 'Paused', completed: 'Completed',
    failed: 'Failed', cancelled: 'Cancelled', blocked: 'Blocked',
  },
} as const

export const AGENT_RUN_OUTPUT_INVALID_COPY = {
  textBudget: 'Output exceeds the text budget.',
  stderrBudget: 'Stderr exceeds the text budget.',
  cliRecordTooLarge: 'A CLI record exceeds the record size limit.',
  cliRecordRejected: 'A CLI record was rejected',
  streamRejected: 'agent tool stream was rejected',
  cliEventUnknown: (sha256: string) => `A CLI event is unknown (SHA-256 ${sha256}).`,
  cliRecordMalformed: 'A CLI record is malformed.',
  guestOutputTruncated: (droppedBytes: number) => `Guest output was truncated by ${droppedBytes} bytes.`,
  frameLimitExceeded: 'Guest output exceeded the frame limit.',
  egressDenied: (host: string) => `Egress to ${host} was denied.`,
  stdoutNotUtf8: 'Stdout is not UTF-8.',
  stderrNotUtf8: 'Stderr is not UTF-8.',
  boundedTextRejected: 'Output text was rejected by its bounds.',
  sessionRedactionFailed: 'CLI session identifier redaction failed.',
  guestSerialTailTooLarge: 'Guest serial console tail exceeds its bound.',
  toolingRejections: {
    denied: 'agent tool call was denied',
    staleGrant: 'agent tool grant is stale',
    timedOut: 'agent tool call timed out',
    cancelled: 'agent tool call was cancelled',
    rejectedResult: 'agent tool result was rejected',
    pathRejected: 'agent tool path was rejected',
    modelRejected: 'agent tool model was rejected',
    modelUnavailable: 'agent tool model is unavailable',
    limitExceeded: 'agent tool limit was exceeded',
    protocolRejected: 'agent tool protocol was rejected',
    serverActivationRejected: 'agent tool server activation was rejected',
    serverLaunchRejected: 'agent tool server launch was rejected',
  },
  streamRejections: {
    recordSize: 'a stream record is empty or exceeds its size limit',
    recordNotJson: 'a stream record is not valid JSON',
    streamLimit: 'the stream exceeds its record or byte limit',
    field: 'a stream record has a missing or invalid field',
    outOfRange: 'a stream record field is out of range',
    transition: 'a stream record arrived in an invalid sequence',
    eventCount: 'a stream record does not map to exactly one event',
    ending: 'the stream ended in an invalid state',
    sessionMissing: 'the stream has no session',
    resumeWithoutLimit: 'resume was requested without a pending account limit',
    unknownEvent: 'the stream contains an unknown event',
  },
} as const

type AgentRunOutputInvalidCause = Extract<NonNullable<AgentRun['failure']>, { outputInvalid: unknown }>['outputInvalid']['cause']
type AgentToolingRejection = Extract<AgentRunOutputInvalidCause, { cliRecordRejected: unknown }>['cliRecordRejected']['rejection']
type AgentStreamRejection = Extract<AgentToolingRejection, { streamRejected: unknown }>['streamRejected']['cause']

export function agentStreamRejectionReason(cause: AgentStreamRejection): string {
  if (typeof cause === 'string') return AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections[cause]
  if ('field' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.field
  if ('outOfRange' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.outOfRange
  if ('transition' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.transition
  if ('eventCount' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.eventCount
  if ('ending' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.ending
  if ('unknownEvent' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.unknownEvent
  const unhandled: never = cause
  return unhandled
}

export function agentToolingRejectionReason(rejection: AgentToolingRejection): string {
  if (typeof rejection === 'string') return AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections[rejection]
  if ('streamRejected' in rejection) {
    return `${AGENT_RUN_OUTPUT_INVALID_COPY.streamRejected}: ${agentStreamRejectionReason(rejection.streamRejected.cause)}`
  }
  const unhandled: never = rejection
  return unhandled
}

export function agentRunOutputInvalidReason(cause: AgentRunOutputInvalidCause): string {
  if (typeof cause === 'object') {
    if ('cliRecordRejected' in cause) {
      const rejection = cause.cliRecordRejected.rejection
      const text = agentToolingRejectionReason(rejection)
      return `${AGENT_RUN_OUTPUT_INVALID_COPY.cliRecordRejected}: ${text}.`
    }
    if ('cliEventUnknown' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.cliEventUnknown(cause.cliEventUnknown.sha256)
    if ('guestOutputTruncated' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.guestOutputTruncated(cause.guestOutputTruncated.droppedBytes)
    if ('egressDenied' in cause) return AGENT_RUN_OUTPUT_INVALID_COPY.egressDenied(cause.egressDenied.host)
  } else {
    const text = AGENT_RUN_OUTPUT_INVALID_COPY[cause]
    return text
  }
  const unhandled: never = cause
  return unhandled
}

export const AGENT_RUN_FAILURE_STAGES = {
  admission: 'Admission failed',
  preflight: 'Refused at preflight',
  recovering: 'Blocked during recovery',
  running: 'Failed while running',
  session: 'CLI session failed',
  stopping: 'Failed while stopping',
  saving: 'Failed while saving',
  worktree: 'Worktree check failed',
} as const
export type AgentRunFailureStage = keyof typeof AGENT_RUN_FAILURE_STAGES
type FailureCode<Failure> = Failure extends string ? Failure : keyof Failure
type AgentRunFailureCode = FailureCode<NonNullable<AgentRun['failure']>>
const AGENT_RUN_FAILURE_STAGE_BY_CODE: Readonly<Record<AgentRunFailureCode, AgentRunFailureStage>> = {
  admission: 'admission', isolationUnavailable: 'preflight',
  modelRequired: 'preflight', subscriptionRefreshFailed: 'preflight', modelUnavailable: 'preflight',
  invalidRequest: 'preflight', invalidRequestAt: 'preflight', validation: 'preflight',
  outputUnread: 'preflight',
  environmentConfigurationInvalid: 'preflight', environmentConfigurationVersion: 'preflight',
  environmentRepositoryUnavailable: 'preflight', environmentSetupUnsupported: 'preflight',
  environmentSetupFailed: 'preflight', environmentSetupTimedOut: 'preflight',
  environmentNetworkUnavailable: 'preflight', environmentLayerUnavailable: 'preflight',
  environmentRestoreUnavailable: 'preflight', environmentOverlayUnavailable: 'preflight',
  leaseOccupied: 'preflight', leaseFenced: 'preflight', worktreeChanged: 'worktree',
  sourceUnavailable: 'preflight', userLayerBaseIncompatible: 'preflight', parentFlowEnded: 'recovering',
  stagedBundleMismatch: 'preflight',
  modelRejected: 'running', toolDenied: 'running', toolStaleGrant: 'running', toolTimedOut: 'running',
  toolCancelled: 'running', toolResultRejected: 'running', toolPathRejected: 'running',
  toolLimitExceeded: 'running', toolProtocolRejected: 'running', toolStreamRejected: 'running',
  toolServerActivationRejected: 'running', toolServerLaunchRejected: 'running',
  sessionUnavailable: 'session', inboxDeliveryFailed: 'running', inboxRelayUnavailable: 'running',
  inboxRelayExited: 'running', agentCliExited: 'running', inboxProtocolRejected: 'running', runnerLost: 'running',
  runnerFailed: 'running', runnerHostRejected: 'running', runnerExitCode: 'running', runnerStageFailed: 'running', outputInvalid: 'running', egressSocketStalled: 'running', limitAttemptsExhausted: 'running',
  stopUnconfirmed: 'stopping', persistence: 'saving',
}
export const AGENT_RUN_FAILURE_CODES = Object.keys(AGENT_RUN_FAILURE_STAGE_BY_CODE)

function isAgentRunFailureCode(code: string): code is AgentRunFailureCode {
  return Object.prototype.hasOwnProperty.call(AGENT_RUN_FAILURE_STAGE_BY_CODE, code)
}

export function agentRunFailureText(failure: AgentRun['failure'], state: AgentRun['state']): string | null {
  if (failure === null) return null
  const cause = agentRunUnavailableReason(failure)
  if (cause === null) return null
  const code = agentRunFailureCode(failure)
  if (code === null || !isAgentRunFailureCode(code)) return cause
  const stage = state === 'recoveryBlocked' && (failure === 'worktreeChanged' || failure === 'stopUnconfirmed')
    ? 'recovering' : AGENT_RUN_FAILURE_STAGE_BY_CODE[code]
  return AGENT_RUN_COPY.failureText(AGENT_RUN_FAILURE_STAGES[stage], cause)
}

export type AgentRecordedLogPhase = 'loading' | 'ready' | 'unavailable' | 'empty'

export function agentRunUnavailableReason(failure: AgentRun['failure']): string | null {
  if (failure === null) return null
  if (typeof failure === 'object') {
    if ('invalidRequestAt' in failure) {
      return typeof failure.invalidRequestAt === 'string'
        ? AGENT_RUN_COPY.invalidRequestAt(failure.invalidRequestAt) : AGENT_RUN_COPY.runFailed
    }
    if ('validation' in failure) {
      const validation = failure.validation
      return validation !== null && typeof validation === 'object'
        && 'reason' in validation && typeof validation.reason === 'string'
        ? AGENT_RUN_COPY.validation(validation.reason) : AGENT_RUN_COPY.runFailed
    }
    if ('agentCliExited' in failure) {
      const exit = failure.agentCliExited
      const code = typeof exit.code === 'number' && Number.isInteger(exit.code) && exit.code !== 0 ? exit.code : null
      const diagnostic = typeof exit.diagnostic === 'string' ? exit.diagnostic : null
      if (code === null) return AGENT_RUN_COPY.runFailed
      return `${AGENT_RUN_COPY.agentCliExited} ${code}${diagnostic ? `: ${diagnostic}` : '.'}`
    }
    if ('inboxRelayExited' in failure) return AGENT_RUN_COPY.inboxRelayExited
    if ('runnerHostRejected' in failure) {
      const cause = failure.runnerHostRejected.cause
      return AGENT_RUN_COPY.runnerHostRejected(cause.phase, cause.operation, cause.predicate)
    }
  }
  if (typeof failure === 'string' && !Object.prototype.hasOwnProperty.call(AGENT_RUN_FAILURE_STAGE_BY_CODE, failure)) {
    return AGENT_RUN_COPY.runFailed
  }
  if (typeof failure === 'object' && 'stagedBundleMismatch' in failure) {
    const mismatch = failure.stagedBundleMismatch
    return `${AGENT_RUN_COPY.stagedBundleMismatch}: ${mismatch.path}; expected SHA-256 ${mismatch.expectedSha256} (${mismatch.expectedBytes} bytes), actual SHA-256 ${mismatch.actualSha256} (${mismatch.actualBytes} bytes).`
  }
  if (typeof failure === 'object' && 'runnerStageFailed' in failure) {
    return AGENT_RUN_COPY.runnerStageFailed(failure.runnerStageFailed.stage)
  }
  if (typeof failure === 'object' && 'runnerExitCode' in failure) {
    return AGENT_RUN_COPY.runnerExitCode(failure.runnerExitCode.code)
  }
  if (typeof failure === 'object' && 'outputInvalid' in failure) {
    return agentRunOutputInvalidReason(failure.outputInvalid.cause)
  }
  switch (failure) {
    case 'modelRequired': return AGENT_RUN_COPY.modelRequired
    case 'subscriptionRefreshFailed': return AGENT_RUN_COPY.subscriptionRefreshFailed
    case 'modelUnavailable': return AGENT_RUN_COPY.modelUnavailable
    case 'modelRejected': return AGENT_RUN_COPY.modelRejected
    case 'toolDenied': return AGENT_RUN_COPY.toolDenied
    case 'toolStaleGrant': return AGENT_RUN_COPY.toolStaleGrant
    case 'toolTimedOut': return AGENT_RUN_COPY.toolTimedOut
    case 'toolCancelled': return AGENT_RUN_COPY.toolCancelled
    case 'toolResultRejected': return AGENT_RUN_COPY.toolResultRejected
    case 'toolPathRejected': return AGENT_RUN_COPY.toolPathRejected
    case 'toolLimitExceeded': return AGENT_RUN_COPY.toolLimitExceeded
    case 'toolProtocolRejected': return AGENT_RUN_COPY.toolProtocolRejected
    case 'toolStreamRejected': return AGENT_RUN_COPY.toolStreamRejected
    case 'toolServerActivationRejected': return AGENT_RUN_COPY.toolServerActivationRejected
    case 'toolServerLaunchRejected': return AGENT_RUN_COPY.toolServerLaunchRejected
    case 'invalidRequest': return AGENT_RUN_COPY.invalidRequest
    case 'outputUnread': return AGENT_RUN_COPY.outputUnread
    case 'environmentConfigurationInvalid': return AGENT_RUN_COPY.environmentConfigurationInvalid
    case 'environmentConfigurationVersion': return AGENT_RUN_COPY.environmentConfigurationVersion
    case 'environmentRepositoryUnavailable': return AGENT_RUN_COPY.environmentRepositoryUnavailable
    case 'environmentSetupUnsupported': return AGENT_RUN_COPY.environmentSetupUnsupported
    case 'environmentSetupFailed': return AGENT_RUN_COPY.environmentSetupFailed
    case 'environmentSetupTimedOut': return AGENT_RUN_COPY.environmentSetupTimedOut
    case 'environmentNetworkUnavailable': return AGENT_RUN_COPY.environmentNetworkUnavailable
    case 'environmentLayerUnavailable': return AGENT_RUN_COPY.environmentLayerUnavailable
    case 'environmentRestoreUnavailable': return AGENT_RUN_COPY.environmentRestoreUnavailable
    case 'environmentOverlayUnavailable': return AGENT_RUN_COPY.environmentOverlayUnavailable
    case 'worktreeChanged': return AGENT_RUN_COPY.worktreeChanged
    case 'sourceUnavailable': return AGENT_RUN_COPY.runSourceUnavailable
    case 'sessionUnavailable': return AGENT_RUN_COPY.sessionUnavailable
    case 'inboxDeliveryFailed': return AGENT_RUN_COPY.inboxDeliveryFailed
    case 'inboxProtocolRejected': return AGENT_RUN_COPY.inboxProtocolRejected
    case 'admission': return AGENT_RUN_COPY.admission
    case 'isolationUnavailable': return AGENT_RUN_COPY.isolationUnavailable
    case 'leaseOccupied': return AGENT_RUN_COPY.leaseOccupied
    case 'leaseFenced': return AGENT_RUN_COPY.leaseFenced
    case 'inboxRelayUnavailable': return AGENT_RUN_COPY.inboxRelayUnavailable
    case 'userLayerBaseIncompatible': return AGENT_RUN_COPY.userLayerBaseIncompatible
    case 'runnerLost': return AGENT_RUN_COPY.runnerLost
    case 'parentFlowEnded': return AGENT_RUN_COPY.parentFlowEnded
    case 'runnerFailed': return AGENT_RUN_COPY.runnerFailed
    case 'egressSocketStalled': return AGENT_RUN_COPY.egressSocketStalled
    case 'limitAttemptsExhausted': return AGENT_RUN_COPY.limitAttemptsExhausted
    case 'stopUnconfirmed': return AGENT_RUN_COPY.stopUnconfirmed
    case 'persistence': return AGENT_RUN_COPY.persistence
    default: {
      const unhandled: never = failure
      return unhandled
    }
  }
}

export function agentRunFailureCode(failure: AgentRun['failure']): string | null {
  if (failure === null) return null
  const value: unknown = failure
  if (typeof value === 'object' && value !== null) {
    const [code] = Object.keys(value)
    if (code !== undefined) return code
  }
  return String(failure)
}
