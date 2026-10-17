import { useComponentErrorRouting } from '@/composables/componentFailureRouting';
import { useFlowDesigner } from '@/composables/useFlowDesigner';

import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, inject, onBeforeUnmount, onMounted, ref, watch, type InjectionKey } from 'vue';
import { archiveFlow, createFlow, duplicateFlow, getFlow, getFlowExecution, getFlowExecutionForRun, importFlowYaml, listFlowExecutions, listFlows, restoreFlow, startFlowExecution, saveFlowDraft, saveFlowVersion, validateFlow } from '@/api/flows';
import { listRecentBusInbox } from '@/api/agentBus';
import { layoutFlow } from '@/composables/flowLayout';
import { FLOW_BUILTIN_ID, FLOW_COPY, FLOW_DELIVERY_APPROVED_OUTCOME, FLOW_DUPLICATE_SUFFIX, FLOW_EXECUTION_POLL_MS, FLOW_ID_PREFIX, FLOW_DELIVERY_INTEGRATE, FLOW_GATE_OUTCOMES, FLOW_MAX_YAML_BYTES, FLOW_VALIDATION_COPY, FLOW_FAILURE_STATES, FLOW_POLLING_STATES } from '@/constants/flows';
import { AGENT_BUS_PAGE_LIMIT } from '@/constants/agentBus';
import type { AgentRunDetail, AgentRunId, BusConversationEntry, BusConversationReceipt, BusPrincipalId, FlowDefinition, FlowExecution, FlowRecord, FlowSimulation, FlowSummary } from '@/types/generated/bindings';
import type { NodeCanvasGraph } from '@/types/nodeCanvas';
import { useBackgroundTasksStore } from '@/stores/backgroundTasks';
import type { BackgroundTaskNotice } from '@/stores/backgroundTasks';
import { useIssueFlowDraftStore } from '@/stores/issueFlowDraft';
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks';
import { SANDBOX_FALLBACK_REASONS, SANDBOX_GUEST_IMAGE_PROBE_FAILURES } from '@/constants/settings';
import { useSettingsStore } from '@/stores/settings';
import { useShellStore } from '@/stores/shell';
import { commands } from '@/api/ipcCommands';
import { ipcErrorCode, retryTransientRead } from '@/utils/ipcError';
import { storeToRefs } from 'pinia';
import { useFlowExecutionsStore } from '@/stores/flowExecutions';


type FlowTab = 'overview' | 'designer' | 'runs' | 'simulations' | 'versions'
type FlowNode = FlowDefinition['nodes'][number]
type Phase = 'loading' | 'ready' | 'unavailable'

export type FlowViewProps = {
  runId?: AgentRunId | null
  runDetail?: AgentRunDetail | null
  runHistoryPhase?: 'loading' | 'ready' | 'unavailable' | 'error'
  showRun?: boolean
  busPrincipalId?: BusPrincipalId | null
  workspaceReceipts?: BusConversationEntry[]
  workspaceReceiptsPhase?: 'idle' | 'loading' | 'ready' | 'unavailable' | 'error'
  repositoryPath?: string | null
  targetBranch?: string | null
  executionId?: string | null
}
export type FlowViewEmit = {
  (event: 'openWorkbench'): void
  (event: 'openRun', id: AgentRunId): void
}

export function useFlowWorkspace(props: FlowViewProps, emit: FlowViewEmit) {
const workspaceReceipts = computed(() => props.workspaceReceipts?.filter(row => row.delivery !== null || row.receipts.length > 0) ?? [])

const backgroundTasks = useBackgroundTasksStore()
const flowExecutions = useFlowExecutionsStore()
const { executionList } = storeToRefs(flowExecutions)
const settings = useSettingsStore()
const shell = useShellStore()
const repositoryOptIn = ref<'loading' | 'enabled' | 'disabled' | 'unavailable'>('loading')
const repositoryOptInPath = ref<string | null>(null)
const repositoryOptInPending = ref(false)
let repositorySettingsGeneration = 0
const FLOW_OPT_IN_READ_SCOPE = 'repository-opt-in-read'
const FLOW_OPT_IN_WRITE_SCOPE = 'repository-opt-in-write'
function loadRepositoryOptIn(path: string): void {
  const generation = ++repositorySettingsGeneration
  repositoryOptInPath.value = path
  repositoryOptIn.value = 'loading'
  void retryTransientRead(() => commands.getRepositorySettings(path)).then(result => {
    if (generation !== repositorySettingsGeneration) return
    repositoryOptIn.value = result.status === 'ok'
      ? result.data.osSandboxAgentsEnabled ? 'enabled' : 'disabled'
      : 'unavailable'
    if (result.status === 'ok') backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: path,
      subject: FLOW_COPY.osSandboxOptInUnavailable, identityKey: FLOW_OPT_IN_READ_SCOPE })
    else backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path,
      subject: FLOW_COPY.osSandboxOptInUnavailable, identityKey: FLOW_OPT_IN_READ_SCOPE }, result.error.message,
    { available: () => props.repositoryPath === path && !repositoryOptInPending.value,
      run: () => loadRepositoryOptIn(path) }, true, result.error.code)
  }).catch((reason: unknown) => {
    if (generation === repositorySettingsGeneration) {
      repositoryOptIn.value = 'unavailable'
      backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path,
        subject: FLOW_COPY.osSandboxOptInUnavailable, identityKey: FLOW_OPT_IN_READ_SCOPE }, errorText(reason),
      { available: () => props.repositoryPath === path && !repositoryOptInPending.value,
        run: () => loadRepositoryOptIn(path) }, true, ipcErrorCode(reason))
    }
  })
}
watch(() => props.repositoryPath, path => {
  repositorySettingsGeneration += 1
  repositoryOptInPath.value = null
  repositoryOptIn.value = 'loading'
  repositoryOptInPending.value = false
  if (path) loadRepositoryOptIn(path)
}, { immediate: true })
const runIsolationUnavailable = computed(() => {
  const backend = settings.agentStatus?.effectiveBackend
  return backend == null || (backend === 'osSandbox'
    && (repositoryOptInPath.value !== props.repositoryPath || repositoryOptIn.value !== 'enabled'))
})
const runIsolationReason = computed(() => {
  const status = settings.agentStatus
  if (status === null) return FLOW_COPY.isolationStatusUnavailable
  if (status.effectiveBackend === 'osSandbox') {
    if (!props.repositoryPath) return FLOW_COPY.repositoryRequired
    if (repositoryOptInPath.value !== props.repositoryPath || repositoryOptIn.value === 'loading') {
      return FLOW_COPY.osSandboxOptInLoading
    }
    if (repositoryOptIn.value === 'unavailable') return FLOW_COPY.osSandboxOptInUnavailable
    if (repositoryOptIn.value === 'disabled') return FLOW_COPY.osSandboxOptInRequired
  }
  const reason = status.fallbackReason
  return reason === null ? FLOW_COPY.isolationUnavailable
    : typeof reason === 'string'
      ? SANDBOX_FALLBACK_REASONS[reason] ?? FLOW_COPY.isolationUnavailable
      : SANDBOX_GUEST_IMAGE_PROBE_FAILURES[reason.guestImageUnreadable]
})
const showOsSandboxOptIn = computed(() => settings.agentStatus?.effectiveBackend === 'osSandbox'
  && !!props.repositoryPath && repositoryOptInPath.value === props.repositoryPath
  && repositoryOptIn.value === 'disabled')
function enableOsSandbox(): void {
  const path = props.repositoryPath
  if (!path || repositoryOptInPath.value !== path || repositoryOptInPending.value) return
  if (repositoryOptIn.value !== 'disabled') return
  const generation = repositorySettingsGeneration
  repositoryOptInPending.value = true
  void retryTransientRead(() => commands.setOsSandboxAgentsEnabled(path, true)).then(result => {
    if (generation !== repositorySettingsGeneration) return
    repositoryOptIn.value = result.status === 'ok' && result.data.osSandboxAgentsEnabled
      ? 'enabled' : 'unavailable'
    if (repositoryOptIn.value === 'enabled') backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: path,
      subject: FLOW_COPY.osSandboxOptInUnavailable, identityKey: FLOW_OPT_IN_WRITE_SCOPE })
    else backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path,
      subject: FLOW_COPY.osSandboxOptInUnavailable, identityKey: FLOW_OPT_IN_WRITE_SCOPE },
    result.status === 'error' ? result.error.message : FLOW_COPY.osSandboxOptInUnavailable,
    { available: () => props.repositoryPath === path && !repositoryOptInPending.value,
      run: () => { repositoryOptIn.value = 'disabled'; enableOsSandbox() } },
    true, result.status === 'error' ? result.error.code : 'validation')
  }).catch((reason: unknown) => {
    if (generation === repositorySettingsGeneration) {
      repositoryOptIn.value = 'unavailable'
      backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path,
        subject: FLOW_COPY.osSandboxOptInUnavailable, identityKey: FLOW_OPT_IN_WRITE_SCOPE }, errorText(reason),
      { available: () => props.repositoryPath === path && !repositoryOptInPending.value,
        run: () => { repositoryOptIn.value = 'disabled'; enableOsSandbox() } }, true, ipcErrorCode(reason))
    }
  }).finally(() => {
    if (generation === repositorySettingsGeneration) repositoryOptInPending.value = false
  })
}
function openIsolationSettings(): void { shell.openSettings('sandboxing') }

const phase = ref<Phase>('loading')
const summaries = ref<FlowSummary[]>([])
const record = ref<FlowRecord | null>(null)
const draft = ref<FlowDefinition | null>(null)
const query = ref('')
const tab = ref<FlowTab>('overview')
const inspectorOpenByTab = ref<Record<FlowTab, boolean>>({
  overview: true, designer: true, runs: true, simulations: true, versions: true,
})
const editor = ref<'visual' | 'yaml'>('visual')
const selectedNodeId = ref<string | null>(null)
const labelInput = ref<InstanceType<typeof GcTextInput> | null>(null)
const nameDialog = ref(false)
const newName = ref('')
const importOpen = ref(false)
const importText = ref('')
const yamlText = ref('')
const yamlError = ref<string | null>(null)
const yamlErrorLine = ref<number | null>(null)
const operationError = ref<string | null>(null)
useComponentErrorRouting(operationError, backgroundTasks, () => ({
  repoPath: props.repositoryPath, subject: FLOW_COPY.title, identityKey: 'operation',
}))
const validationError = ref<string | null>(null)
useComponentErrorRouting(validationError, backgroundTasks, () => ({
  repoPath: props.repositoryPath, subject: FLOW_COPY.title, identityKey: 'validation',
}))
useComponentErrorRouting(yamlError, backgroundTasks, () => ({
  repoPath: props.repositoryPath, subject: FLOW_COPY.title, identityKey: 'yaml',
}))
const validating = ref(false)
const pending = ref(false)
const versionYaml = ref<Record<number, string>>({})
const choices = ref<Record<string, string>>({})
const simulation = ref<FlowSimulation | null>(null)
backgroundTasks.observeNotices(() => executionList.value, list => list.phase === 'unavailable' ? [{
  kind: 'failure', start: { kind: 'component-progress', repoPath: props.repositoryPath,
    subject: FLOW_COPY.title, identityKey: 'execution-list' }, message: list.reason,
}] : [])
const openedExecution = ref<FlowExecution | null>(null)
const selectedExecutionId = ref<string | null>(null)
const runFilter = ref<'all' | 'running' | 'completed' | 'failed'>('all')
const selectedVersionNumber = ref<number | null>(null)
watch(record, value => {
  if (value === null) selectedVersionNumber.value = null
  else if (!value.versions.some(version => version.number === selectedVersionNumber.value)) {
    selectedVersionNumber.value = value.versions.at(-1)?.number ?? null
  }
})
const linkedRunFlow = ref<{ runId: AgentRunId; flowId: string } | null>(null)
const packageTitle = ref('')
const runModalOpen = ref(false)
const packageBrief = ref('')
const issueFlowDraft = useIssueFlowDraftStore()
function applyIssueFlowDraft(): void {
  const repositoryPath = props.repositoryPath
  if (repositoryPath === null || repositoryPath === undefined || record.value === null || runIsolationUnavailable.value) return
  const prepared = issueFlowDraft.take(repositoryPath)
  if (prepared === null) return
  packageTitle.value = prepared.title
  packageBrief.value = prepared.brief
  runModalOpen.value = true
}
watch(() => issueFlowDraft.draft, applyIssueFlowDraft)
watch(runIsolationUnavailable, unavailable => { if (!unavailable) applyIssueFlowDraft() })
const packagePlan = ref('')
const packageTargetBranch = ref(props.targetBranch ?? '')
watch(() => props.targetBranch, branch => { if (!runModalOpen.value) packageTargetBranch.value = branch ?? '' })
watch(() => props.repositoryPath, () => { packageTargetBranch.value = props.targetBranch ?? '' })
const checkpointPending = ref(false)
let executionPoll: ReturnType<typeof setInterval> | null = null
const simulationStep = ref(0)
const clipboard = ref<FlowNode[]>([])
const past = ref<FlowDefinition[]>([])
const future = ref<FlowDefinition[]>([])
const dirty = ref(false)
const busReceipts = ref<BusConversationReceipt[]>([])
const busReceiptsPhase = ref<'idle' | 'loading' | 'ready' | 'unavailable'>('idle')
const receiptNotices = ref<BackgroundTaskNotice[]>([])
backgroundTasks.observeNotices(() => receiptNotices.value, notices => notices, { flush: 'sync' })
let busReceiptGeneration = 0
const recordedRun = computed(() => props.showRun && props.runHistoryPhase === 'ready'
  && props.runId !== null && props.runId !== undefined && props.runDetail !== null
  && props.runDetail !== undefined && props.runDetail.run.runId === props.runId ? props.runDetail : null)
backgroundTasks.observeNotices(() => recordedRun.value, run =>
  run !== null && (run.nextStepSequence !== null || run.nextArtifactId !== null) ? [{
    kind: 'warning', start: { kind: 'component-progress', repoPath: props.repositoryPath,
      subject: FLOW_COPY.runState, identityKey: run.run.runId }, message: FLOW_COPY.partialRun,
  }] : [])
const runInCurrentFlow = computed(() => {
  const runId = props.runId
  if (!props.showRun || !runId) return false
  const flowId = record.value?.summary.id
  if (flowId === undefined) return true
  if (linkedRunFlow.value?.runId === runId) return linkedRunFlow.value.flowId === flowId
  return executionList.value.phase === 'available' && executionList.value.executions.some(execution =>
    execution.flowId === flowId && execution.nodes.some(node => node.agentRunIds.includes(runId)))
})
const runUnavailable = computed(() => runInCurrentFlow.value
  && (props.runHistoryPhase === 'unavailable' || props.runHistoryPhase === 'error'))
backgroundTasks.observeNotices(() => runUnavailable.value, value => value ? [{
  kind: 'failure', start: { kind: 'component-progress', repoPath: props.repositoryPath,
    subject: FLOW_COPY.title, identityKey: 'run-history' }, message: FLOW_COPY.runUnavailable,
}] : [])
watch(() => [props.showRun, props.runId, props.busPrincipalId] as const, ([showRun, runId, principalId]) => {
  const generation = ++busReceiptGeneration
  busReceipts.value = []
  receiptNotices.value = []
  if (!showRun || !runId || !principalId) {
    busReceiptsPhase.value = 'idle'
    return
  }
  busReceiptsPhase.value = 'loading'
  void listRecentBusInbox(principalId, AGENT_BUS_PAGE_LIMIT).then(page => {
    if (generation !== busReceiptGeneration) return
    busReceipts.value = page.rows.flatMap(row => row.message.sender === runId
      ? row.delivery === null ? [] : [row.delivery]
      : row.receipts.filter(receipt => receipt.recipient === runId))
    receiptNotices.value = busReceipts.value.flatMap(receipt => receipt.refusalReason ? [{
      kind: 'failure' as const, start: { kind: 'component-progress' as const, repoPath: props.repositoryPath,
        subject: FLOW_COPY.receipts, identityKey: receipt.id }, message: receipt.refusalReason,
    }] : [])
    busReceiptsPhase.value = 'ready'
  }).catch(() => {
    if (generation === busReceiptGeneration) {
      busReceiptsPhase.value = 'unavailable'
      receiptNotices.value = [{ kind: 'failure', start: { kind: 'component-progress', repoPath: props.repositoryPath,
        subject: FLOW_COPY.receipts, identityKey: runId }, message: FLOW_COPY.receiptsUnavailable }]
    }
  })
}, { immediate: true })
let selectionGeneration = 0

const filteredSummaries = computed(() => summaries.value.filter(flow =>
  flow.name.toLocaleLowerCase().includes(query.value.trim().toLocaleLowerCase())
  || flow.id.toLocaleLowerCase().includes(query.value.trim().toLocaleLowerCase())))
const { selectedNode, nodeType, branchingNodes, canSaveVersion, simulationEvents, currentEvent,
  canvasGraph, errorText, clone, edgeId, edit, undo, redo, connect, deleteEdge, deleteNodes, moveNodes,
  insertNode, copyNodes, pasteNodes, duplicateNodes, autoLayout, setNodeLabel, focusInspector,
  setNodeSetting, switchEditor, applyYaml, showVersionYaml, copyVersion, runSimulation } = useFlowDesigner({
  draft, editor, selectedNodeId, labelInput, yamlText, yamlError, yamlErrorLine, validationError,
  validating, pending, versionYaml, choices, simulation, simulationStep, clipboard, past, future,
  dirty, tab, record, operationError, availableExecutions: () => availableExecutions.value,
  selectedExecution: () => selectedExecution.value, persistDraft,
})
const availableExecutions = computed(() => executionList.value.phase === 'available' && !runUnavailable.value
  ? executionList.value.executions : [])
backgroundTasks.observeNotices(() => availableExecutions.value, executions => {
  const notices: BackgroundTaskNotice[] = []
  for (const execution of executions) {
    if (execution.state === 'unavailable' || execution.state === 'needs_attention') {
      const failed = [...execution.events].reverse().find(event => event.state === 'failed')
      const outcome = failed?.outcome
      const reason = outcome?.startsWith(FLOW_COPY.isolationRefusalPrefix)
        ? FLOW_COPY.isolationUnavailable : outcome ?? FLOW_COPY.executionStates[execution.state]
      const subject = failed === undefined ? FLOW_COPY.execution : `${FLOW_COPY.execution} · ${failed.nodeId}`
      notices.push({ kind: 'failure', start: { kind: 'component-progress', repoPath: execution.package.repositoryPath,
        subject, identityKey: execution.id }, message: reason })
    }
  }
  return notices
})
const filteredExecutions = computed(() => availableExecutions.value.filter(execution => {
  if (runFilter.value === 'all') return true
  if (runFilter.value === 'completed') return execution.state === 'completed'
  if (runFilter.value === 'failed') return FLOW_FAILURE_STATES.has(execution.state)
  return execution.state !== 'completed' && !FLOW_FAILURE_STATES.has(execution.state)
}))
const selectedExecution = computed(() => runUnavailable.value ? null
  : availableExecutions.value.find(item => item.id === selectedExecutionId.value)
    ?? (openedExecution.value?.id === selectedExecutionId.value ? openedExecution.value : null))
watch([tab, selectedExecutionId], ([activeTab]) => {
  if (activeTab === 'runs') selectedNodeId.value = selectedExecution.value?.currentNodeId ?? null
})
watch([tab, selectedExecutionId, () => selectedExecution.value?.state], ([activeTab, executionId, state], _, onCleanup) => {
  if (activeTab !== 'runs' || executionId === null || record.value === null
    || state === undefined || !FLOW_POLLING_STATES.has(state)) return
  const flowId = record.value.summary.id
  const timer = setInterval(() => { void refreshExecutions(flowId) }, FLOW_EXECUTION_POLL_MS)
  onCleanup(() => clearInterval(timer))
})
function canResumeExecution(execution: FlowExecution): boolean {
  if (execution.state === 'interrupted') return true
  if (execution.state !== 'unavailable') return false
  const node = execution.definition.nodes.find(item => item.id === execution.currentNodeId)
  if (node?.type !== FLOW_DELIVERY_INTEGRATE) return false
  let passed = false
  let approved = false
  for (const event of execution.events) {
    if (event.nodeId !== node.id || event.state !== 'waiting') continue
    if (event.outcome !== null && FLOW_GATE_OUTCOMES.has(event.outcome)) {
      passed = event.outcome === 'passed'
      approved = false
    } else if (event.outcome === FLOW_DELIVERY_APPROVED_OUTCOME && passed) {
      approved = true
    }
  }
  return passed && approved
}
async function refresh(): Promise<void> {
  phase.value = 'loading'
  operationError.value = null
  try {
    summaries.value = await listFlows()
    phase.value = 'ready'
    backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: props.repositoryPath ?? null,
      subject: FLOW_COPY.title, identityKey: 'list' })
  } catch (reason: unknown) {
    summaries.value = []
    record.value = null
    draft.value = null
    phase.value = 'unavailable'
    backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: props.repositoryPath,
      subject: FLOW_COPY.title, identityKey: 'list' }, errorText(reason),
    { available: () => phase.value === 'unavailable', run: () => { void refresh() } }, true, ipcErrorCode(reason))
  }
}

async function openFlow(id: string): Promise<void> {
  const generation = ++selectionGeneration
  pending.value = true
  operationError.value = null
  try {
    const loaded = await getFlow(id)
    if (generation !== selectionGeneration) return
    record.value = loaded
    selectedVersionNumber.value = loaded.versions.at(-1)?.number ?? null
    executionList.value = { phase: 'loading' }
    openedExecution.value = null
    selectedExecutionId.value = null
    try {
      const loaded = await listFlowExecutions(id)
      if (generation !== selectionGeneration) return
      executionList.value = { phase: 'available', executions: loaded }
      const linked = loaded.find(execution => execution.nodes.some(node => node.agentRunIds.includes(props.runId ?? '')))
      selectedExecutionId.value = linked?.id ?? loaded[0]?.id ?? null
    } catch {
      if (generation !== selectionGeneration) return
      executionList.value = { phase: 'unavailable', reason: FLOW_COPY.executionUnavailable }
    }
    const positioned = clone(loaded.draft)
    const initialGraph: NodeCanvasGraph = { nodes: positioned.nodes.map(node => ({
      id: node.id, label: node.label, subtitle: node.type, icon: '', x: node.position.x, y: node.position.y,
      state: 'idle', input: true, problems: [],
      outputs: (nodeType(node.type)?.outcomes ?? []).map(outcome => ({ id: outcome, label: outcome })),
    })), edges: positioned.edges.map(edge => ({
      id: edgeId(edge), from: edge.from, port: edge.outcome, to: edge.to, label: edge.outcome, taken: false,
    })) }
    const initialLayout = layoutFlow(initialGraph)
    for (const node of positioned.nodes) {
      const position = initialLayout.positions.get(node.id)
      if (position !== undefined) node.position = position
    }
    draft.value = positioned
    selectedNodeId.value = null
    simulation.value = loaded.simulations[0] ?? null
    simulationStep.value = 0
    choices.value = {}
    tab.value = 'overview'
    editor.value = 'visual'
    dirty.value = false
    past.value = []
    future.value = []
    versionYaml.value = {}
    applyIssueFlowDraft()
  } catch {
    if (generation === selectionGeneration) {
      operationError.value = FLOW_COPY.unavailableDetail
      phase.value = 'unavailable'
      record.value = null
      draft.value = null
    }
  } finally {
    if (generation === selectionGeneration) pending.value = false
  }
}

function back(): void {
  selectionGeneration += 1
  runModalOpen.value = false
  record.value = null
  draft.value = null
  executionList.value = { phase: 'loading' }
  openedExecution.value = null
  selectedExecutionId.value = null
  operationError.value = null
  tab.value = 'overview'
}

function openExecution(id: string): void {
  selectedExecutionId.value = id
  selectedNodeId.value = null
  tab.value = 'runs'
}

async function refreshExecutions(flowId: string): Promise<void> {
  try {
    const loaded = await listFlowExecutions(flowId)
    if (record.value?.summary.id !== flowId) return
    executionList.value = { phase: 'available', executions: loaded }
    if (selectedExecutionId.value === null || !loaded.some(item => item.id === selectedExecutionId.value)) {
      selectedExecutionId.value = loaded[0]?.id ?? null
    }
  } catch {
    if (record.value?.summary.id === flowId) {
      executionList.value = { phase: 'unavailable', reason: FLOW_COPY.executionUnavailable }
      openedExecution.value = null
      selectedExecutionId.value = null
    }
  }
}

function startExecution(): void {
  const flow = record.value
  const version = flow?.versions.at(-1)?.number
  const repositoryPath = props.repositoryPath
  const targetBranch = packageTargetBranch.value.trim()
  const title = packageTitle.value.trim()
  const brief = packageBrief.value.trim()
  if (flow === null || version === undefined || repositoryPath === null || repositoryPath === undefined
    || !targetBranch || !title || checkpointPending.value || runIsolationUnavailable.value) return
  const plan = packagePlan.value.split('\n').map(line => line.trim()).filter(Boolean)
  checkpointPending.value = true
  operationError.value = null
  executionPoll = setInterval(() => { void refreshExecutions(flow.summary.id) }, FLOW_EXECUTION_POLL_MS)
  void backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'flows', repoPath: repositoryPath, subject: flow.summary.name },
    () => startFlowExecution(flow.summary.id, version, {
      repositoryPath, targetBranch, title, brief, plan: plan.length > 0 ? plan : null,
    }), { publishMessage: false }).then(execution => {
      selectedExecutionId.value = execution.id
      runModalOpen.value = false
      tab.value = 'runs'
      return refreshExecutions(flow.summary.id)
    }).catch(error => { operationError.value = errorText(error) }).finally(() => {
      checkpointPending.value = false
      if (executionPoll !== null) clearInterval(executionPoll)
      executionPoll = null
    })
}

function actOnCheckpoint(action: 'approve' | 'reject' | 'stop', nodeId: string, revision: number): void {
  const execution = selectedExecution.value
  if (execution === null || execution.currentNodeId !== nodeId || checkpointPending.value) return
  checkpointPending.value = true
  operationError.value = null
  executionPoll = setInterval(() => { void refreshExecutions(execution.flowId) }, FLOW_EXECUTION_POLL_MS)
  void backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'flows', repoPath: execution.package.repositoryPath, subject: execution.definition.name },
    () => flowExecutions.decide(action, execution.id, revision)).then(() => {
      return refreshExecutions(execution.flowId)
    }).catch(error => { operationError.value = errorText(error) }).finally(() => {
      checkpointPending.value = false
      if (executionPoll !== null) clearInterval(executionPoll)
      executionPoll = null
    })
}

async function create(): Promise<void> {
  const name = newName.value.trim()
  if (!name || pending.value) return
  pending.value = true
  operationError.value = null
  try {
    const source = summaries.value.find(item => item.id === FLOW_BUILTIN_ID)
    if (source === undefined) throw new Error(FLOW_COPY.unavailable)
    const builtIn = await getFlow(source.id)
    const definition = clone(builtIn.draft)
    definition.id = `${FLOW_ID_PREFIX}${crypto.randomUUID()}`
    definition.name = name
    const created = await createFlow(definition)
    summaries.value = await listFlows()
    nameDialog.value = false
    newName.value = ''
    record.value = created
    draft.value = clone(created.draft)
    tab.value = 'designer'
    editor.value = 'visual'
    selectedNodeId.value = null
    past.value = []
    future.value = []
    dirty.value = false
  } catch (error) {
    operationError.value = errorText(error)
  } finally {
    pending.value = false
  }
}

async function importYaml(): Promise<void> {
  if (pending.value) return
  pending.value = true
  operationError.value = null
  try {
    const created = await importFlowYaml(importText.value)
    summaries.value = await listFlows()
    record.value = created
    draft.value = clone(created.draft)
    importOpen.value = false
    importText.value = ''
    tab.value = 'designer'
    editor.value = 'visual'
    dirty.value = false
  } catch (error) {
    operationError.value = errorText(error)
  } finally {
    pending.value = false
  }
}

async function readImportFile(event: Event): Promise<void> {
  const file = (event.target as HTMLInputElement).files?.[0]
  if (file === undefined) return
  if (file.size > FLOW_MAX_YAML_BYTES) {
    operationError.value = FLOW_VALIDATION_COPY.flow_yaml
    return
  }
  try {
    importText.value = await file.text()
    operationError.value = null
  } catch {
    operationError.value = FLOW_COPY.fileReadFailed
  }
}

async function duplicate(id: string): Promise<void> {
  if (pending.value) return
  const source = summaries.value.find(item => item.id === id)
  if (source === undefined) return
  pending.value = true
  operationError.value = null
  try {
    const created = await duplicateFlow(id, `${FLOW_ID_PREFIX}${crypto.randomUUID()}`, `${source.name}${FLOW_DUPLICATE_SUFFIX}`)
    summaries.value = await listFlows()
    await openFlow(created.summary.id)
  } catch (error) {
    operationError.value = errorText(error)
  } finally {
    pending.value = false
  }
}

async function setArchived(id: string, archived: boolean): Promise<void> {
  if (pending.value) return
  pending.value = true
  operationError.value = null
  try {
    const summary = archived ? await archiveFlow(id) : await restoreFlow(id)
    summaries.value = summaries.value.map(item => item.id === id ? summary : item)
    if (record.value?.summary.id === id) record.value = { ...record.value, summary }
  } catch (error) {
    operationError.value = errorText(error)
  } finally {
    pending.value = false
  }
}

async function persistDraft(): Promise<FlowRecord | null> {
  if (draft.value === null) return null
  const snapshot = clone(draft.value)
  const saved = await saveFlowDraft(snapshot)
  if (draft.value !== null && JSON.stringify(draft.value) === JSON.stringify(snapshot)) {
    dirty.value = false
    record.value = saved
  }
  return saved
}

async function saveDraft(): Promise<void> {
  if (pending.value) return
  pending.value = true
  operationError.value = null
  try {
    await persistDraft()
    summaries.value = await listFlows()
  } catch (error) {
    operationError.value = errorText(error)
  } finally {
    pending.value = false
  }
}

async function saveVersion(): Promise<void> {
  if (!canSaveVersion.value || draft.value === null) return
  const snapshot = clone(draft.value)
  pending.value = true
  operationError.value = null
  try {
    await validateFlow(draft.value)
    const saved = await persistDraft()
    if (saved === null) return
    await saveFlowVersion(saved.summary.id)
    record.value = await getFlow(saved.summary.id)
    summaries.value = await listFlows()
    dirty.value = draft.value !== null && JSON.stringify(draft.value) !== JSON.stringify(snapshot)
  } catch (error) {
    operationError.value = errorText(error)
  } finally {
    pending.value = false
  }
}


onMounted(() => {
  void settings.loadAgentStatus()
  void (async () => {
    await refresh()
    if (!props.executionId && (!props.showRun || !props.runId)) return
    try {
      const linked = props.executionId
        ? await getFlowExecution(props.executionId) : await getFlowExecutionForRun(props.runId as AgentRunId)
      if (linked === null) return
      if (props.showRun && props.runId) linkedRunFlow.value = { runId: props.runId, flowId: linked.flowId }
      await openFlow(linked.flowId)
      if (record.value?.summary.id !== linked.flowId) return
      if (executionList.value.phase === 'available') {
        const executions = executionList.value.executions
        executionList.value = {
          phase: 'available',
          executions: executions.some(execution => execution.id === linked.id)
            ? executions : [linked, ...executions],
        }
      } else {
        openedExecution.value = linked
      }
      selectedExecutionId.value = linked.id
      tab.value = 'runs'
    } catch {
      executionList.value = { phase: 'unavailable', reason: FLOW_COPY.executionUnavailable }
      openedExecution.value = null
      selectedExecutionId.value = null
    }
  })()
})
onBeforeUnmount(() => {
  if (executionPoll !== null) clearInterval(executionPoll)
})

  return {
    props, phase, record, draft, query, tab, inspectorOpenByTab, editor, selectedNodeId, labelInput,
    nameDialog, newName, importOpen, importText, yamlText, yamlErrorLine, pending,
    versionYaml, choices, simulation, selectedExecutionId,
    packageTitle, runModalOpen, packageBrief, packagePlan, packageTargetBranch, checkpointPending, simulationStep,
    runIsolationUnavailable, runIsolationReason, showOsSandboxOptIn, repositoryOptIn,
    repositoryOptInPending, enableOsSandbox, openIsolationSettings,
    past, future, dirty, busReceipts, busReceiptsPhase, recordedRun,
    runUnavailable, filteredSummaries, selectedNode, nodeType, branchingNodes, canSaveVersion,
    simulationEvents, currentEvent, availableExecutions, filteredExecutions, selectedExecution,
    canvasGraph, runFilter,
    selectedVersionNumber, workspaceReceipts, canResumeExecution,
    edit, undo, redo, refresh, openFlow, back, openExecution, refreshExecutions, startExecution,
    actOnCheckpoint, create, importYaml, readImportFile, duplicate, setArchived, saveDraft,
    saveVersion, connect, deleteEdge, deleteNodes, moveNodes, insertNode, copyNodes, pasteNodes,
    duplicateNodes, autoLayout, setNodeLabel, focusInspector, setNodeSetting, switchEditor,
    applyYaml, showVersionYaml, copyVersion, runSimulation, emit,
  }
}

export type FlowWorkspace = ReturnType<typeof useFlowWorkspace>
export const flowWorkspaceKey: InjectionKey<FlowWorkspace> = Symbol('flow-workspace')
export function useFlowWorkspaceContext(): FlowWorkspace {
  const context = inject(flowWorkspaceKey)
  if (context === undefined) throw new Error('Flow workspace is unavailable')
  return context
}
