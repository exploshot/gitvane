import type { FlowNodeType } from '@/types/generated/bindings'
import type { NodeCanvasEdge } from '@/types/nodeCanvas'

export function flowEdgeLabel(edge: Pick<NodeCanvasEdge, 'label' | 'takenCount'>): string {
  return `${edge.label}${edge.takenCount ? ` · ${edge.takenCount}` : ''}`
}

export const FLOW_FAILURE_STATES = new Set(['failed', 'failure', 'unavailable', 'error', 'rejected', 'interrupted', 'exhausted', 'needs_attention'])

export function visibleFlowState(value: string | null | undefined): string {
  return value === null || value === undefined || FLOW_FAILURE_STATES.has(value) ? '' : value
}

export const FLOW_CANVAS = {
  nodeWidth: 232,
  nodeHeight: 88,
  grid: 16,
  portSize: 8,
  portOffset: 24,
  edgeCornerRadius: 12,
  nodeHorizontalGap: 48,
  nodeVerticalGap: 24,
  minZoom: 0.85,
  referenceWidth: 1600,
  referenceHeight: 420,
  mainRowY: 240,
  upperRowY: 104,
  lowerRowY: 364,
  backLaneGap: 28,
  backLaneRows: [20, 48, 76, 208, 224, 344],
  routeMargin: 16,
  routeChannel: 20,
  labelGap: 8,
  zoomFactor: 1.2,
  percent: 100,
  overviewHeightMin: 360,
  overviewHeightMax: 620,
  fitPadding: 32,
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
export const FLOW_MINUTE_MS = 60_000
export const FLOW_HOUR_MS = 60 * FLOW_MINUTE_MS
export const FLOW_DAY_MS = 24 * FLOW_HOUR_MS
export const FLOW_YAML_VALIDATION_DELAY_MS = 400
export const FLOW_MILLIS_PER_SECOND = 1_000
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
  doneNode: 'Done',
  runFlow: 'Run flow',
  addPlan: 'Add a plan (optional)',
  noExecutionsYet: 'No executions yet',
  noExecutionsDetail: 'Run this flow to see its execution history here.',
  currentVersion: 'Current version',
  nodeCount: 'Node count',
  entryNode: 'Entry node',
  lastSaved: 'Last saved',
  unavailableValue: 'Unavailable',
  timeJustNow: 'Just now',
  timeMinutes: (count: number) => `${count}m ago`,
  timeHours: (count: number) => `${count}h ago`,
  timeDays: (count: number) => `${count}d ago`,
  durationSeconds: (count: number) => `${count}s`,
  durationMinutes: (count: number) => `${count}m`,
  noExecution: 'No execution has been recorded for this flow.',
  runsEmpty: 'Select a run from the ledger to inspect its recorded history.',
  executions: 'Executions',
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
  nodeData: 'Node run data',
  inputPackage: 'Input package',
  agentRuns: 'Agent runs',
  localPullRequests: 'Local pull requests',
  reviewVerdicts: 'Review verdicts',
  gateResults: 'Gate results',
  eventTimeline: 'Event timeline',
  approve: 'Approve',
  resume: 'Resume',
  reject: 'Reject',
  noExecutionData: 'No execution data for this node.',
  executionUnavailable: 'Execution history unavailable.',
  seconds: 's',
  selectedRun: 'Selected agent run',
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
  validation: 'Validation',
  valid: 'All outcomes are connected.',
  simulationRun: 'Run simulation',
  simulationEmpty: 'Choose outcomes and run a simulation.',
  simulationNoWorkers: 'Simulation traces the graph without starting workers or changing Git.',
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
  zoomIn: 'Zoom in',
  zoomOut: 'Zoom out',
  fit: 'Fit',
  autoLayout: 'Auto layout',
  undo: 'Undo',
  redo: 'Redo',
  deleteEdge: 'Delete connection',
  invalidNode: 'Node has validation errors',
  invalidConnection: 'Invalid connection',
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
  repository_path_unavailable: 'The repository is unavailable. Reopen it before starting this flow.',
  repository_not_found: 'The repository is unavailable. Reopen it before starting this flow.',
}
