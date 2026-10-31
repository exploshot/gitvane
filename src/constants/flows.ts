import { sandboxFallbackReason } from '@/constants/settings'
import type { FlowNodeType, IpcError } from '@/types/generated/bindings'

export const FLOW_WORKSPACE_FAILURE_IDENTITY = {
  operation: 'operation',
  validation: 'validation',
  yaml: 'yaml',
  list: 'list',
} as const

export type FlowWorkspaceFailureIdentity = typeof FLOW_WORKSPACE_FAILURE_IDENTITY[keyof typeof FLOW_WORKSPACE_FAILURE_IDENTITY]
export const FLOW_WORKSPACE_FAILURE_KEY = 'flow-workspace'
export const FLOW_NOTICE_IDENTITY = {
  executionList: 'execution-list',
} as const

export const FLOW_FAILURE_STATES = new Set(['failed', 'failure', 'unavailable', 'error', 'rejected', 'interrupted', 'exhausted', 'needs_attention'])
export const FLOW_TERMINAL_STATES = new Set(['completed', 'rejected', 'stopped'])
export const FLOW_CHECKPOINT_STATES = new Set(['waiting_review', 'waiting_delivery', 'waiting_gate_retry'])
export const FLOW_POLLING_STATES = new Set(['running', 'waiting_review', 'waiting_delivery', 'waiting_gate_retry'])
export const FLOW_RESUMED_OUTCOME = 'resumed'
export const FLOW_DELIVERY_APPROVED_OUTCOME = 'approved'
export const FLOW_GATE_OUTCOMES = new Set(['passed', 'failed'])

export function visibleFlowState(value: string | null | undefined): string {
  return value === null || value === undefined || FLOW_FAILURE_STATES.has(value) ? '' : value
}

export const FLOW_CANVAS = {
  nodeWidth: 172,
  nodeHeight: 76,
  nodeCheckpointHeight: 34,
  nodeOutputTop: 52,
  nodeOutputPitch: 18,
  nodeBottomPadding: 14,
  nodeTitleFontSize: 14,
  minReadableTitleSize: 12,
  grid: 16,
  portSize: 8,
  minPortLabelSize: 11,
  edgeCornerRadius: 12,
  nodeHorizontalGap: 48,
  nodeVerticalGap: 60,
  minZoom: 0.86,
  referenceWidth: 900,
  referenceHeight: 430,
  mainRowY: 232,
  backLaneGap: 28,
  routeClearance: 12,
  routeChannelSpacing: 12,
  routeStubLength: 12,
  labelGap: 8,
  zoomFactor: 1.2,
  percent: 100,
  fitPadding: 24,
} as const

export const FLOW_NODE_TYPES: readonly {
  type: FlowNodeType
  label: string
  group: 'Trigger' | 'Agents' | 'Control' | 'Delivery'
  icon: string
  outcomes: readonly string[]
  input: boolean
}[] = [
  { type: 'package.received', label: 'Package received', group: 'Trigger', icon: '◈', outcomes: ['received'], input: false },
  { type: 'agents.plan', label: 'Plan tasks', group: 'Agents', icon: '◇', outcomes: ['completed'], input: true },
  { type: 'agents.run', label: 'Run agents', group: 'Agents', icon: '◆', outcomes: ['completed', 'failed'], input: true },
  { type: 'agents.review', label: 'Review', group: 'Agents', icon: '◎', outcomes: ['accepted', 'changes_needed'], input: true },
  { type: 'control.retry', label: 'Repair', group: 'Control', icon: '↻', outcomes: ['retry', 'exhausted'], input: true },
  { type: 'control.attention', label: 'Needs attention', group: 'Control', icon: '!', outcomes: [], input: true },
  { type: 'delivery.harvest', label: 'Harvest', group: 'Delivery', icon: '↓', outcomes: ['completed'], input: true },
  { type: 'delivery.integrate', label: 'Gate & integrate', group: 'Delivery', icon: '✓', outcomes: ['passed', 'failed'], input: true },
  { type: 'delivery.cleanup', label: 'Cleanup', group: 'Delivery', icon: '□', outcomes: [], input: true },
]

export const FLOW_GROUPS = ['Trigger', 'Agents', 'Control', 'Delivery'] as const
export const FLOW_TABS = ['overview', 'designer', 'runs', 'simulations', 'versions'] as const
export const FLOW_MAX_PARALLEL_AGENTS = 16
export const FLOW_MAX_STEPS = 500
export const FLOW_MAX_RETRIES = 10
export const FLOW_DEFAULT_CONCURRENCY = 1
export const FLOW_DEFAULT_RETRIES = 2
export const FLOW_MAX_YAML_BYTES = 250_000
export const FLOW_MAX_POSITION = 6_000
export const FLOW_ID_PREFIX = 'flow-'
export const FLOW_EXECUTION_POLL_MS = 1_000
export const FLOW_RECENT_EXECUTION_LIMIT = 5
export const FLOW_INSPECTOR_WIDTH_PX = 280
export const FLOW_INSPECTOR_COLLAPSED_WIDTH_PX = 40
export const FLOW_MINUTE_MS = 60_000
export const FLOW_HOUR_MS = 60 * FLOW_MINUTE_MS
export const FLOW_DAY_MS = 24 * FLOW_HOUR_MS
export const FLOW_YAML_VALIDATION_DELAY_MS = 400
export const FLOW_BUILTIN_ID = 'implement-review-deliver'
export const FLOW_DELIVERY_INTEGRATE = 'delivery.integrate' as FlowNodeType
export const FLOW_DUPLICATE_SUFFIX = ' copy'
export const FLOW_DEFAULT_ROLE = 'From task plan'
export const FLOW_WORKSPACE = 'isolated'
export const FLOW_PROVIDERS = ['auto', 'codex', 'antigravity', 'openrouter', 'dsh'] as const

export const FLOW_COPY = {
  title: 'Flows',
  subtitle: 'Define how work moves from package to delivery.',
  search: 'Search flows',
  newFlow: 'New flow',
  importYaml: 'Import YAML',
  duplicate: 'Duplicate',
  archive: 'Archive',
  restore: 'Restore',
  open: 'Open',
  back: 'Flows',
  emptyLibrary: 'No flows match this search.',
  unavailable: 'Flow library unavailable',
  unavailableDetail: 'The saved flow library could not be opened. Try again.',
  retry: 'Retry',
  overview: 'Overview',
  designer: 'Designer',
  runs: 'Runs',
  simulations: 'Simulations',
  versions: 'Versions',
  recentExecutions: 'Recent executions',
  flowDetails: 'Flow details',
  collapseInspector: 'Collapse side panel',
  expandInspector: 'Expand side panel',
  openInDesigner: 'Open in designer',
  refresh: 'Refresh',
  filterStatus: 'Execution status',
  filterAll: 'All',
  filterRunning: 'Running',
  filterCompleted: 'Completed',
  filterFailed: 'Failed',
  selectExecution: 'Select an execution to inspect it.',
  startedAt: 'Started',
  targetBranch: 'Target branch',
  duration: 'Duration',
  nodeTrail: 'Node trail',
  stepTrace: 'Step trace',
  versionCount: 'Versions',
  versionDetails: 'Version details',
  selectVersion: 'Select a version to inspect it.',
  openWorkbench: 'Open in Workbench',
  workspaceReceipts: 'Repository message receipts',
  workspaceReceiptsScope: 'Message receipts for this repository',
  workspaceReceiptsLoading: 'Loading message receipts…',
  noWorkspaceReceipts: 'No message receipts for this repository.',
  receiptStates: {
    pending: 'Pending',
    held: 'Held',
    leased: 'In delivery',
    acked: 'Delivered',
    dead: 'Delivery failed',
    refused: 'Refused',
  },
  executionStates: {
    running: 'Running',
    interrupted: 'Interrupted',
    waiting_review: 'Waiting for review',
    waiting_delivery: 'Waiting for delivery',
    waiting_gate_retry: 'Waiting for gate retry',
    completed: 'Completed',
    rejected: 'Rejected',
    stopped: 'Stopped',
    needs_attention: 'Needs attention',
    unavailable: 'Unavailable',
  },
  doneNode: 'done',
  missingSimulationNode: 'Simulation step has no matching flow node.',
  runFlow: 'Run flow',
  isolationUnavailable: 'Agent isolation is unavailable on this host.',
  isolationStatusUnavailable: 'Agent isolation status could not be loaded. Try opening isolation settings.',
  isolationSettings: 'Isolation settings',
  repositoryRequired: 'Open a repository before starting a flow.',
  osSandboxOptInLoading: 'Checking this repository’s OS sandbox setting…',
  osSandboxOptInUnavailable: 'Could not check this repository’s OS sandbox setting.',
  osSandboxOptInRequired: 'This repository must allow the weaker OS sandbox before a flow can run.',
  enableOsSandbox: 'Allow OS sandbox for this repository',
  isolationRefusalPrefix: 'agent run refused: required agent run isolation MicroVm is unavailable',
  isolationRefusalReasonSeparator: ': ',
  isolationRefusalReasonLabel: 'Reason:',
  addPlan: 'Add a plan (optional)',
  noExecutionsYet: 'No executions yet',
  noExecutionsDetail: 'Use Run flow above to see execution history here.',
  saveVersionFirst: 'Save a version in Designer to enable Run flow above.',
  currentVersion: 'Current version',
  nodeCount: 'Node count',
  entryNode: 'Entry node',
  unavailableValue: 'Unavailable',
  timeJustNow: 'Just now',
  timeMinutes: (count: number) => `${count}m ago`,
  timeHours: (count: number) => `${count}h ago`,
  timeDays: (count: number) => `${count}d ago`,
  durationSeconds: (count: number) => `${count}s`,
  durationMinutes: (count: number) => `${count}m`,
  noExecution: 'No execution has been recorded for this flow.',
  noMatchingExecutions: 'No executions match this filter.',
  noExecutionDetail: 'Use Run flow above to start one.',
  startExecution: 'Start execution',
  packageTitle: 'Package title',
  packageTitleHint: 'Give this execution a name.',
  packageTitlePlaceholder: 'Name this package',
  packageBrief: 'Package brief',
  packageBriefPlaceholder: 'Describe what the agents should deliver',
  packageBriefHint: 'What should the agents deliver?',
  packagePlan: 'Supplied plan, one task per line',
  packagePlanPlaceholder: 'One task per line',
  packagePlanHint: 'Enter one task per line.',
  stop: 'Stop',
  execution: 'Execution',
  allRuns: 'All runs',
  pinnedVersion: (version: number) => `Saved version ${version}`,
  nodeStates: {
    queued: 'Queued', running: 'Running', waiting: 'Waiting for checkpoint',
    completed: 'Completed', failed: 'Failed', needs_attention: 'Needs attention',
  },
  canvasStates: {
    idle: '', queued: 'Queued', running: 'Running', waiting: 'Waiting for checkpoint',
    done: 'Completed', failed: 'Failed', attention: 'Needs attention',
  },
  attemptCount: (count: number, total: number) => `${count}/${total}`,
  edgeTakenCount: (count: number) => `${count}×`,
  eventTimeline: 'Event timeline',
  nodeEvents: 'Node events',
  outcomeLabel: 'Outcome',
  outcomeNames: {
    received: 'Received', completed: 'Completed', failed: 'Failed',
    accepted: 'Accepted', changes_needed: 'Changes needed', retry: 'Retry',
    exhausted: 'Attempts exhausted', passed: 'Passed', resumed: 'Resumed',
    interrupted: 'Interrupted', interrupted_before_start: 'Interrupted before start',
    task_completed: 'Task completed', approved: 'Approved',
  } as Record<string, string>,
  packageBriefLabel: 'Package brief',
  suppliedPlan: 'Supplied plan',
  noPlan: 'No plan supplied.',
  nodeData: 'Node run data',
  agentRuns: 'Agent runs',
  localPullRequests: 'Local pull requests',
  reviewVerdicts: 'Review verdicts',
  gateResults: 'Gate results',
  approve: 'Approve',
  resume: 'Resume',
  reject: 'Reject',
  executionUnavailable: 'Execution history unavailable.',
  selectedRun: 'Selected agent run',
  selectedRunTitle: (runId: string) => `Selected agent run · ${runId}`,
  runUnlinked: 'This run has no recorded flow link. Its history is shown separately from the flow definition.',
  runUnavailable: 'The selected run history is unavailable.',
  runState: 'Run state',
  executionPath: 'Recorded execution path',
  noRecordedSteps: 'No execution steps were recorded.',
  receipts: 'Delivery receipts',
  noReceipts: 'No recent delivery receipts were recorded.',
  receiptsUnavailable: 'Delivery receipts are unavailable.',
  artifacts: 'Recorded artifacts',
  noArtifacts: 'No artifacts were recorded.',
  partialRun: 'More run records are available in Workbench.',
  attempt: 'attempt',
  bytes: 'bytes',
  visual: 'Visual',
  yaml: 'YAML',
  editorMode: 'Editor mode',
  chooseOutcome: 'Choose outcome',
  applyYaml: 'Apply YAML',
  saveDraft: 'Save draft',
  saveVersion: 'Save version',
  newFlowName: 'Flow name',
  create: 'Create',
  cancel: 'Cancel',
  importText: 'Paste a flow definition in YAML',
  importFile: 'Choose a YAML file',
  nodeLabel: 'Label',
  maxParallelAgents: 'Max parallel agents',
  maxSteps: 'Max steps',
  nodes: 'nodes',
  connections: 'connections',
  portInput: 'input',
  role: 'Role',
  provider: 'Provider',
  concurrency: 'Concurrency',
  workspace: 'Workspace',
  maxAttempts: 'Maximum repair attempts',
  inspector: 'Node settings',
  noNode: 'Select a node to edit its settings.',
  simulationRun: 'Run simulation',
  simulationEmpty: 'Choose outcomes and run a simulation.',
  previous: 'Previous step',
  next: 'Next step',
  step: 'Step',
  copyToDraft: 'Copy to draft',
  viewYaml: 'View YAML',
  version: 'Version',
  noVersions: 'No saved versions yet.',
  archived: 'Archived',
  active: 'Active',
  creator: 'Add node',
  searchNodes: 'Search node types',
  autoLayout: 'Auto layout',
  undo: 'Undo',
  redo: 'Redo',
  deleteEdge: 'Delete connection',
  invalidNode: 'Node has validation errors',
  connectionRequired: 'Connect every outcome.',
  invalidFlow: 'The flow is invalid.',
  changesUnsaved: 'Unsaved changes',
  fileReadFailed: 'The selected file could not be read.',
  operationFailed: 'The flow operation failed.',
} as const

export const FLOW_VALIDATION_COPY: Record<string, string> = {
  flow_version: 'Unsupported flow schema version.',
  flow_identity: 'Flow ID and name are required.',
  flow_limits: 'Flow limits are outside the supported range.',
  flow_size: 'Flow has too many nodes or connections.',
  flow_node_id: 'Node IDs must be unique and use letters, numbers, dashes or underscores.',
  flow_node_shape: 'A node has an invalid label or position.',
  flow_settings: 'A node has invalid settings.',
  flow_trigger: 'Use exactly one Package received trigger with no incoming connection.',
  flow_worker: 'Add at least one Run agents node.',
  flow_unknown_node: 'A connection names a missing node.',
  flow_unknown_outcome: 'A connection uses an outcome that node does not have.',
  flow_duplicate_outcome: 'An outcome has more than one connection.',
  flow_unwired_outcome: 'Connect every declared outcome.',
  flow_unreachable: 'Every node must be reachable from Package received.',
  flow_unbounded_cycle: 'Every cycle must pass through Repair.',
  flow_yaml: 'YAML is invalid or too large.',
  flow_simulation_choice: 'A simulation choice is invalid.',
  flow_simulation_limit: 'Simulation exceeded the step limit.',
  flow_not_found: 'This flow is no longer available.',
  flow_version_not_found: 'This saved version is no longer available.',
  flow_duplicate_id: 'A flow with this ID already exists.',
  flow_package: 'The package is invalid.',
  flow_execution_not_found: 'This execution is no longer available.',
  flow_checkpoint: 'This checkpoint is no longer waiting for a decision.',
  flow_execution_changed: 'This execution changed. Reload it and try again.',
  flow_execution_unavailable: 'A flow execution resource is unavailable.',
  agent_run_isolation_unavailable: FLOW_COPY.isolationUnavailable,
  repository_path_unavailable: 'The repository is unavailable. Reopen it before starting this flow.',
  repository_not_found: 'The repository is unavailable. Reopen it before starting this flow.',
}

export function flowValidationErrorText(code: string): string {
  return Object.hasOwn(FLOW_VALIDATION_COPY, code) ? FLOW_VALIDATION_COPY[code] : FLOW_COPY.operationFailed
}

export function flowIpcErrorText(error: IpcError): string {
  const text = flowValidationErrorText(error.code)
  const refusal = error.refusal?.kind === 'agentRun' ? sandboxFallbackReason(error.refusal.microVmRefusal ?? null) : null
  return refusal === null ? text : `${text} ${refusal}`
}
