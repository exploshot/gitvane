<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, toRaw, watch } from 'vue'
import {
  FlowApiError, approveFlowExecution, archiveFlow, createFlow, duplicateFlow, exportFlowYaml, getFlow,
  getFlowExecution, getFlowExecutionForRun,
  importFlowYaml, listFlowExecutions, listFlows, parseFlowYaml, rejectFlowExecution, renderFlowYaml, restoreFlow,
  startFlowExecution, stopFlowExecution,
  saveFlowDraft, saveFlowVersion, simulateFlow, validateFlow,
} from '@/api/flows'
import { listRecentBusInbox } from '@/api/agentBus'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import GcFlowYamlEditor from '@/components/molecules/GcFlowYamlEditor.vue'
import { layoutFlow, routeFlow } from '@/composables/flowLayout'
import {
  FLOW_BUILTIN_ID, FLOW_CANVAS, FLOW_COPY, FLOW_DEFAULT_CONCURRENCY, FLOW_DEFAULT_ROLE,
  FLOW_DEFAULT_RETRIES, FLOW_DUPLICATE_SUFFIX, FLOW_EXECUTION_POLL_MS, FLOW_ID_PREFIX,
  FLOW_DELIVERY_INTEGRATE,
  FLOW_MAX_PARALLEL_AGENTS, FLOW_MAX_POSITION, FLOW_MAX_RETRIES, FLOW_MAX_STEPS, FLOW_NODE_TYPES,
  FLOW_MAX_YAML_BYTES, FLOW_MILLIS_PER_SECOND, FLOW_YAML_VALIDATION_DELAY_MS, FLOW_PROVIDERS, FLOW_TABS, FLOW_VALIDATION_COPY, FLOW_WORKSPACE,
  FLOW_FAILURE_STATES, visibleFlowState,
} from '@/constants/flows'
import { AGENT_BUS_COPY, AGENT_BUS_PAGE_LIMIT } from '@/constants/agentBus'
import { AGENT_RUN_SHORT_ID_LENGTH, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY } from '@/constants/agentRuns'
import type {
  AgentRun, AgentRunDetail, AgentRunId, BusConversationEntry, BusConversationReceipt, BusPrincipalId,
  FlowDefinition, FlowExecution, FlowNodeType, FlowRecord, FlowSimulation, FlowSummary,
} from '@/types/generated/bindings'
import type { NodeCanvasGraph, NodeCanvasNode, NodeCanvasState } from '@/types/nodeCanvas'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'

type FlowTab = 'overview' | 'designer' | 'runs' | 'simulations' | 'versions'
type FlowNode = FlowDefinition['nodes'][number]
type FlowEdge = FlowDefinition['edges'][number]
type Phase = 'loading' | 'ready' | 'unavailable'
type ExecutionListState = { phase: 'loading' }
  | { phase: 'available'; executions: FlowExecution[] }
  | { phase: 'unavailable'; reason: string }

const props = defineProps<{
  runs?: AgentRun[]
  runsPhase?: 'idle' | 'loading' | 'ready' | 'repositoryUnavailable' | 'authorization' | 'error'
  runId?: AgentRunId | null
  runDetail?: AgentRunDetail | null
  runHistoryPhase?: 'loading' | 'ready' | 'unavailable' | 'error'
  runSelectionUnavailable?: boolean
  showRun?: boolean
  busPrincipalId?: BusPrincipalId | null
  workspaceReceipts?: BusConversationEntry[]
  workspaceReceiptsPhase?: 'idle' | 'loading' | 'ready' | 'unavailable' | 'error'
  repositoryPath?: string | null
  targetBranch?: string | null
  executionId?: string | null
}>()
const emit = defineEmits<{
  selectRun: [runId: AgentRunId]
  openWorkbench: []
  openRun: [id: AgentRunId]
}>()
const workspaceReceipts = computed(() => props.workspaceReceipts?.filter(row => row.delivery !== null || row.receipts.length > 0) ?? [])

function runTitle(run: AgentRun): string {
  return run.displayName ?? AGENT_WORKBENCH_COPY.runTitle(
    AGENT_WORKBENCH_COPY.runKinds[run.kind], run.runId.slice(0, AGENT_RUN_SHORT_ID_LENGTH))
}
const backgroundTasks = useBackgroundTasksStore()

const phase = ref<Phase>('loading')
const summaries = ref<FlowSummary[]>([])
const record = ref<FlowRecord | null>(null)
const draft = ref<FlowDefinition | null>(null)
const query = ref('')
const tab = ref<FlowTab>('overview')
const editor = ref<'visual' | 'yaml'>('visual')
const selectedNodeId = ref<string | null>(null)
const labelInput = ref<HTMLInputElement | null>(null)
const nameDialog = ref(false)
const newName = ref('')
const importOpen = ref(false)
const importText = ref('')
const yamlText = ref('')
const yamlError = ref<string | null>(null)
const yamlErrorLine = ref<number | null>(null)
let yamlValidationTimer: ReturnType<typeof setTimeout> | null = null
let yamlValidationGeneration = 0
function yamlLine(error: unknown): number {
  const line = error instanceof FlowApiError ? /line\s+(\d+)/i.exec(error.ipcError.message) : null
  return line === null ? 1 : Number(line[1])
}
watch(yamlText, value => {
  yamlValidationGeneration += 1
  if (yamlValidationTimer !== null) clearTimeout(yamlValidationTimer)
  if (editor.value !== 'yaml' || !value.trim()) {
    yamlErrorLine.value = null
    return
  }
  const generation = yamlValidationGeneration
  yamlValidationTimer = setTimeout(() => {
    void parseFlowYaml(value).then(parsed => {
      if (generation === yamlValidationGeneration) yamlErrorLine.value = parsed.id === draft.value?.id ? null : 1
    }).catch(error => {
      if (generation === yamlValidationGeneration) yamlErrorLine.value = yamlLine(error)
    })
  }, FLOW_YAML_VALIDATION_DELAY_MS)
})
const operationError = ref<string | null>(null)
watch(operationError, error => {
  if (error !== null) backgroundTasks.recordFailure({ kind: 'component-progress',
    repoPath: props.repositoryPath, subject: FLOW_COPY.title, identityKey: 'operation' }, error, null)
})
const validationError = ref<string | null>(null)
watch(validationError, error => {
  if (error !== null) backgroundTasks.recordFailure({ kind: 'component-progress',
    repoPath: props.repositoryPath, subject: FLOW_COPY.title, identityKey: 'validation' }, error, null)
})
watch(yamlError, error => {
  if (error !== null) backgroundTasks.recordFailure({ kind: 'component-progress',
    repoPath: props.repositoryPath, subject: FLOW_COPY.title, identityKey: 'yaml' }, error, null)
})
const validating = ref(false)
const pending = ref(false)
const versionYaml = ref<Record<number, string>>({})
const choices = ref<Record<string, string>>({})
const simulation = ref<FlowSimulation | null>(null)
const executionList = ref<ExecutionListState>({ phase: 'loading' })
watch(executionList, list => {
  if (list.phase === 'unavailable') backgroundTasks.recordFailure({ kind: 'component-progress',
    repoPath: props.repositoryPath, subject: FLOW_COPY.title, identityKey: 'execution-list' }, list.reason, null)
})
const openedExecution = ref<FlowExecution | null>(null)
const selectedExecutionId = ref<string | null>(null)
const linkedRunFlow = ref<{ runId: AgentRunId; flowId: string } | null>(null)
const packageTitle = ref('')
const packageBrief = ref('')
const packagePlan = ref('')
const checkpointPending = ref(false)
let executionPoll: ReturnType<typeof setInterval> | null = null
const simulationStep = ref(0)
const clipboard = ref<FlowNode[]>([])
const past = ref<FlowDefinition[]>([])
const future = ref<FlowDefinition[]>([])
const dirty = ref(false)
const busReceipts = ref<BusConversationReceipt[]>([])
const busReceiptsPhase = ref<'idle' | 'loading' | 'ready' | 'unavailable'>('idle')
let busReceiptGeneration = 0
const recordedRun = computed(() => props.showRun && props.runHistoryPhase === 'ready'
  && props.runId !== null && props.runId !== undefined && props.runDetail !== null
  && props.runDetail !== undefined && props.runDetail.run.runId === props.runId ? props.runDetail : null)
watch(recordedRun, run => {
  if (run !== null && (run.nextStepSequence !== null || run.nextArtifactId !== null)) {
    backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
      subject: FLOW_COPY.runState, identityKey: run.run.runId }, FLOW_COPY.partialRun)
  }
})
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
watch(() => [props.showRun, props.runId, props.busPrincipalId] as const, ([showRun, runId, principalId]) => {
  const generation = ++busReceiptGeneration
  busReceipts.value = []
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
    for (const receipt of busReceipts.value) if (receipt.refusalReason) backgroundTasks.recordFailure({
      kind: 'component-progress', repoPath: props.repositoryPath, subject: FLOW_COPY.receipts,
      identityKey: receipt.id,
    }, receipt.refusalReason, null)
    busReceiptsPhase.value = 'ready'
  }).catch(() => {
    if (generation === busReceiptGeneration) {
      busReceiptsPhase.value = 'unavailable'
      backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: props.repositoryPath,
        subject: FLOW_COPY.receipts, identityKey: runId }, FLOW_COPY.receiptsUnavailable, null)
    }
  })
}, { immediate: true })
let validationGeneration = 0
let yamlGeneration = 0
let selectionGeneration = 0

const filteredSummaries = computed(() => summaries.value.filter(flow =>
  flow.name.toLocaleLowerCase().includes(query.value.trim().toLocaleLowerCase())
  || flow.id.toLocaleLowerCase().includes(query.value.trim().toLocaleLowerCase())))
const selectedNode = computed(() => draft.value?.nodes.find(node => node.id === selectedNodeId.value) ?? null)
const nodeType = (kind: FlowNodeType) => FLOW_NODE_TYPES.find(item => item.type === kind)
const branchingNodes = computed(() => draft.value?.nodes.filter(node => (nodeType(node.type)?.outcomes.length ?? 0) > 1 && node.type !== 'control.retry') ?? [])
const canSaveVersion = computed(() => draft.value !== null && !validating.value && validationError.value === null && !pending.value)
const simulationEvents = computed(() => simulation.value?.events ?? [])
const currentEvent = computed(() => simulationEvents.value[simulationStep.value] ?? null)
const availableExecutions = computed(() => executionList.value.phase === 'available' && !runUnavailable.value
  ? executionList.value.executions : [])
watch(availableExecutions, executions => {
  for (const execution of executions) {
    if (FLOW_FAILURE_STATES.has(execution.state)) backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
      subject: FLOW_COPY.execution, identityKey: execution.id }, FLOW_COPY.operationFailed)
  }
})
const latestExecution = computed(() => availableExecutions.value[0] ?? null)
const selectedExecution = computed(() => runUnavailable.value ? null
  : availableExecutions.value.find(item => item.id === selectedExecutionId.value)
    ?? (openedExecution.value?.id === selectedExecutionId.value ? openedExecution.value : null))
const selectedExecutionNode = computed(() => selectedExecution.value?.nodes.find(node => node.nodeId === selectedNodeId.value) ?? null)
const selectedExecutionEvents = computed(() => selectedExecution.value?.events.filter(event => event.nodeId === selectedNodeId.value) ?? [])
function canResumeExecution(execution: FlowExecution): boolean {
  if (execution.state === 'interrupted') return true
  if (execution.state !== 'unavailable') return false
  const node = execution.definition.nodes.find(item => item.id === execution.currentNodeId)
  return node?.type === FLOW_DELIVERY_INTEGRATE
    && execution.events.some(event => event.nodeId === node.id && event.state === 'waiting' && event.outcome === 'passed')
}
const activeDefinition = computed(() => tab.value === 'runs' && selectedExecution.value !== null
  ? selectedExecution.value.definition : tab.value === 'simulations' && simulation.value !== null
    ? simulation.value.definition : draft.value)
function executionNodeState(state: FlowExecution['nodes'][number]['state']): NodeCanvasState {
  if (state === 'completed') return 'done'
  if (state === 'needs_attention') return 'attention'
  return state
}
const canvasGraph = computed<NodeCanvasGraph>(() => {
  const definition = activeDefinition.value
  if (definition === null) return { nodes: [], edges: [] }
  const completed = new Set(simulationEvents.value.slice(0, simulationStep.value).map(event => event.node_id))
  const current = tab.value === 'simulations' ? currentEvent.value : null
  const nodes: NodeCanvasNode[] = definition.nodes.map(node => {
    const type = nodeType(node.type)
    const problems = tab.value === 'designer' ? nodeProblems(node, definition) : []
    const executionNode = tab.value === 'runs' ? selectedExecution.value?.nodes.find(item => item.nodeId === node.id) : undefined
    const attempts = executionNode?.attempts ?? 0
    const duration = executionNode?.startedAtMs !== null && executionNode?.startedAtMs !== undefined
      ? ((executionNode.finishedAtMs ?? selectedExecution.value?.updatedAtMs ?? executionNode.startedAtMs) - executionNode.startedAtMs) / FLOW_MILLIS_PER_SECOND
      : null
    return {
      id: node.id,
      label: node.label,
      subtitle: type?.type ?? node.type,
      icon: type?.icon ?? '?',
      x: node.position.x,
      y: node.position.y,
      state: executionNode ? executionNodeState(executionNode.state)
        : current?.node_id === node.id ? 'waiting' : completed.has(node.id) ? 'done' : 'idle',
      attemptLabel: attempts > 1 ? `${attempts}/${node.settings?.max_attempts ?? attempts}` : undefined,
      durationLabel: duration !== null ? `${duration.toFixed(1)}${FLOW_COPY.seconds}` : undefined,
      checkpoint: tab.value === 'runs' && !checkpointPending.value && selectedExecution.value?.currentNodeId === node.id
        && (selectedExecution.value.state === 'waiting_review' || selectedExecution.value.state === 'waiting_delivery'
          || selectedExecution.value.state === 'waiting_gate_retry'),
      input: type?.input ?? true,
      outputs: (type?.outcomes ?? []).map(outcome => ({ id: outcome, label: outcome })),
      problems,
    }
  })
  const edges = definition.edges.map(edge => ({
    id: edgeId(edge),
    from: edge.from,
    port: edge.outcome,
    to: edge.to,
    label: edge.outcome,
    taken: tab.value === 'runs' ? (selectedExecution.value?.events.some(event => event.nodeId === edge.from && event.state === 'completed' && event.outcome === edge.outcome) ?? false)
      : tab.value === 'simulations' && simulationEvents.value.slice(0, simulationStep.value + 1)
        .some(event => event.node_id === edge.from && event.outcome === edge.outcome),
    takenCount: tab.value === 'runs' ? selectedExecution.value?.events.filter(event => event.nodeId === edge.from && event.state === 'completed' && event.outcome === edge.outcome).length : undefined,
  }))
  const graph = { nodes, edges }
  if (tab.value === 'designer') return graph
  const layout = layoutFlow(graph)
  return { nodes: nodes.map(node => ({ ...node, ...layout.positions.get(node.id)! })), edges }
})

function errorText(error: unknown): string {
  if (error instanceof FlowApiError) {
    return FLOW_VALIDATION_COPY[error.ipcError.code] ?? FLOW_COPY.operationFailed
  }
  return FLOW_COPY.operationFailed
}

function nodeProblems(node: FlowNode, definition: FlowDefinition): string[] {
  const problems: string[] = []
  const type = nodeType(node.type)
  if (type === undefined) return [FLOW_COPY.invalidFlow]
  for (const outcome of type.outcomes) {
    if (!definition.edges.some(edge => edge.from === node.id && edge.outcome === outcome)) {
      problems.push(`${outcome}: ${FLOW_COPY.connectionRequired}`)
    }
  }
  if (node.type === 'agents.run') {
    const settings = node.settings ?? {}
    if (!settings.role?.trim() || !FLOW_PROVIDERS.includes(settings.provider as typeof FLOW_PROVIDERS[number])
      || settings.workspace !== FLOW_WORKSPACE || !settings.concurrency
      || settings.concurrency < 1 || settings.concurrency > definition.limits.max_parallel_agents) {
      problems.push(FLOW_VALIDATION_COPY.flow_settings)
    }
  }
  if (node.type === 'control.retry' && (!node.settings?.max_attempts
    || node.settings.max_attempts < 1 || node.settings.max_attempts > FLOW_MAX_RETRIES)) {
    problems.push(FLOW_VALIDATION_COPY.flow_settings)
  }
  return problems
}

function edgeId(edge: FlowEdge): string {
  return `${edge.from}:${edge.outcome}`
}

function clone(definition: FlowDefinition): FlowDefinition {
  return structuredClone(toRaw(definition))
}

function edit(change: (definition: FlowDefinition) => void): void {
  if (draft.value === null) return
  const before = clone(draft.value)
  const after = clone(before)
  change(after)
  if (JSON.stringify(after) === JSON.stringify(before)) return
  past.value = [...past.value, before]
  future.value = []
  draft.value = after
  dirty.value = true
}

function undo(): void {
  const previous = past.value.at(-1)
  if (previous === undefined || draft.value === null) return
  future.value = [...future.value, clone(draft.value)]
  past.value = past.value.slice(0, -1)
  draft.value = previous
  dirty.value = true
}

function redo(): void {
  const next = future.value.at(-1)
  if (next === undefined || draft.value === null) return
  past.value = [...past.value, clone(draft.value)]
  future.value = future.value.slice(0, -1)
  draft.value = next
  dirty.value = true
}

async function refresh(): Promise<void> {
  phase.value = 'loading'
  operationError.value = null
  try {
    summaries.value = await listFlows()
    phase.value = 'ready'
  } catch (reason: unknown) {
    summaries.value = []
    record.value = null
    draft.value = null
    phase.value = 'unavailable'
    backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: props.repositoryPath,
      subject: FLOW_COPY.title, identityKey: 'list' }, errorText(reason), null)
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
  const targetBranch = props.targetBranch
  const title = packageTitle.value.trim()
  const brief = packageBrief.value.trim()
  if (flow === null || version === undefined || repositoryPath === null || repositoryPath === undefined
    || targetBranch === null || targetBranch === undefined || !title || !brief || checkpointPending.value) return
  const plan = packagePlan.value.split('\n').map(line => line.trim()).filter(Boolean)
  checkpointPending.value = true
  operationError.value = null
  executionPoll = setInterval(() => { void refreshExecutions(flow.summary.id) }, FLOW_EXECUTION_POLL_MS)
  void backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'flows', repoPath: repositoryPath, subject: flow.summary.name },
    () => startFlowExecution(flow.summary.id, version, {
      repositoryPath, targetBranch, title, brief, plan: plan.length > 0 ? plan : null,
    })).then(execution => {
      selectedExecutionId.value = execution.id
      tab.value = 'runs'
      return refreshExecutions(flow.summary.id)
    }).catch(error => { operationError.value = errorText(error) }).finally(() => {
      checkpointPending.value = false
      if (executionPoll !== null) clearInterval(executionPoll)
      executionPoll = null
    })
}

function actOnCheckpoint(action: 'approve' | 'reject' | 'stop', nodeId: string): void {
  const execution = selectedExecution.value
  if (execution === null || execution.currentNodeId !== nodeId || checkpointPending.value) return
  checkpointPending.value = true
  operationError.value = null
  executionPoll = setInterval(() => { void refreshExecutions(execution.flowId) }, FLOW_EXECUTION_POLL_MS)
  const run = action === 'approve' ? approveFlowExecution
    : action === 'reject' ? rejectFlowExecution : stopFlowExecution
  void backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'flows', repoPath: execution.package.repositoryPath, subject: execution.definition.name },
    () => run(execution.id, execution.revision)).then(updated => {
      if (executionList.value.phase === 'available') {
        executionList.value = {
          phase: 'available',
          executions: executionList.value.executions.map(item => item.id === updated.id ? updated : item),
        }
      }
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

function connect(from: string, outcome: string, to: string): void {
  if (from === to) return
  edit(definition => {
    definition.edges = definition.edges.filter(edge => !(edge.from === from && edge.outcome === outcome))
    definition.edges.push({ from, outcome, to })
  })
}

function deleteEdge(id: string): void {
  edit(definition => { definition.edges = definition.edges.filter(edge => edgeId(edge) !== id) })
}

function deleteNodes(ids: string[]): void {
  edit(definition => {
    definition.nodes = definition.nodes.filter(node => !ids.includes(node.id))
    definition.edges = definition.edges.filter(edge => !ids.includes(edge.from) && !ids.includes(edge.to))
  })
  selectedNodeId.value = null
}

function moveNodes(ids: string[], dx: number, dy: number): void {
  edit(definition => {
    for (const node of definition.nodes) {
      if (ids.includes(node.id)) {
        node.position.x = Math.max(0, Math.min(FLOW_MAX_POSITION, node.position.x + dx))
        node.position.y = Math.max(0, Math.min(FLOW_MAX_POSITION, node.position.y + dy))
      }
    }
  })
}

function uniqueNodeId(definition: FlowDefinition, type: string): string {
  const stem = type.replaceAll('.', '-')
  let suffix = 1
  while (definition.nodes.some(node => node.id === `${stem}-${suffix}`)) suffix += 1
  return `${stem}-${suffix}`
}

function insertNode(type: string, x: number, y: number, from: string | null, port: string | null): void {
  const descriptor = FLOW_NODE_TYPES.find(item => item.type === type)
  if (descriptor === undefined) return
  edit(definition => {
    const id = uniqueNodeId(definition, type)
    const settings = type === 'agents.run'
      ? { role: FLOW_DEFAULT_ROLE, provider: FLOW_PROVIDERS[0], concurrency: FLOW_DEFAULT_CONCURRENCY, workspace: FLOW_WORKSPACE }
      : type === 'control.retry' ? { max_attempts: FLOW_DEFAULT_RETRIES } : {}
    definition.nodes.push({
      id, type: descriptor.type, label: descriptor.label,
      position: { x: Math.min(FLOW_MAX_POSITION, x), y: Math.min(FLOW_MAX_POSITION, y) }, settings,
    } as FlowNode)
    if (from !== null && port !== null) {
      const old = definition.edges.find(edge => edge.from === from && edge.outcome === port)
      definition.edges = definition.edges.filter(edge => edge !== old)
      definition.edges.push({ from, outcome: port, to: id })
      const first = descriptor.outcomes[0]
      if (old !== undefined && first !== undefined) definition.edges.push({ from: id, outcome: first, to: old.to })
    }
    selectedNodeId.value = id
  })
}

function copyNodes(ids: string[]): void {
  clipboard.value = draft.value?.nodes.filter(node => ids.includes(node.id)).map(cloneNode) ?? []
}

function pasteNodes(): void {
  if (clipboard.value.length === 0) return
  edit(definition => {
    const copied = clipboard.value.map(node => {
      const next = cloneNode(node)
      next.id = uniqueNodeId(definition, node.type)
      next.position.x = Math.min(FLOW_MAX_POSITION, next.position.x + FLOW_CANVAS.grid)
      next.position.y = Math.min(FLOW_MAX_POSITION, next.position.y + FLOW_CANVAS.grid)
      definition.nodes.push(next)
      return next
    })
    selectedNodeId.value = copied.at(-1)?.id ?? null
  })
}

function cloneNode(node: FlowNode): FlowNode {
  return structuredClone(toRaw(node))
}

function duplicateNodes(ids: string[]): void {
  copyNodes(ids)
  pasteNodes()
}

function autoLayout(): void {
  const layout = layoutFlow(canvasGraph.value)
  edit(definition => {
    for (const node of definition.nodes) {
      const position = layout.positions.get(node.id)
      if (position !== undefined) node.position = position
    }
  })
}

function setNodeLabel(value: string): void {
  const id = selectedNodeId.value
  if (id === null) return
  edit(definition => {
    const node = definition.nodes.find(item => item.id === id)
    if (node !== undefined) node.label = value
  })
}

function focusInspector(id: string): void {
  selectedNodeId.value = id
  void nextTick(() => labelInput.value?.focus())
}

function setNodeSetting(key: 'role' | 'provider' | 'concurrency' | 'workspace' | 'max_attempts', value: string): void {
  const id = selectedNodeId.value
  if (id === null) return
  edit(definition => {
    const node = definition.nodes.find(item => item.id === id)
    if (node === undefined) return
    node.settings ??= {} as FlowNode['settings']
    if (key === 'concurrency' || key === 'max_attempts') {
      node.settings[key] = Number(value)
    } else {
      node.settings[key] = value
    }
  })
}

async function switchEditor(next: 'visual' | 'yaml'): Promise<void> {
  if (next === 'yaml' && draft.value !== null) {
    try {
      yamlText.value = await renderFlowYaml(draft.value)
      yamlError.value = null
    } catch (error) {
      yamlError.value = errorText(error)
    }
  }
  editor.value = next
}

async function applyYaml(): Promise<void> {
  const current = draft.value
  if (current === null) return
  yamlError.value = null
  yamlErrorLine.value = null
  try {
    const parsed = await parseFlowYaml(yamlText.value)
    if (parsed.id !== current.id) {
      yamlError.value = FLOW_VALIDATION_COPY.flow_identity
      yamlErrorLine.value = 1
      return
    }
    edit(definition => {
      definition.name = parsed.name
      definition.limits = parsed.limits
      definition.nodes = parsed.nodes
      definition.edges = parsed.edges
    })
    editor.value = 'visual'
  } catch (error) {
    yamlError.value = errorText(error)
    yamlErrorLine.value = yamlLine(error)
  }
}

async function showVersionYaml(number: number): Promise<void> {
  if (record.value === null) return
  try {
    versionYaml.value = { ...versionYaml.value, [number]: await exportFlowYaml(record.value.summary.id, number) }
  } catch (error) {
    operationError.value = errorText(error)
  }
}

function copyVersion(number: number): void {
  const version = record.value?.versions.find(item => item.number === number)
  if (version === undefined) return
  edit(definition => {
    definition.name = version.definition.name
    definition.limits = clone(version.definition).limits
    definition.nodes = clone(version.definition).nodes
    definition.edges = clone(version.definition).edges
  })
  tab.value = 'designer'
}

async function runSimulation(): Promise<void> {
  if (draft.value === null || !canSaveVersion.value || pending.value) return
  pending.value = true
  operationError.value = null
  try {
    await validateFlow(draft.value)
    const saved = await persistDraft()
    if (saved === null) return
    simulation.value = await simulateFlow(saved.summary.id, choices.value)
    simulationStep.value = 0
    record.value = await getFlow(saved.summary.id)
  } catch (error) {
    operationError.value = errorText(error)
  } finally {
    pending.value = false
  }
}

watch(draft, value => {
  const generation = ++validationGeneration
  if (value === null) {
    validationError.value = null
    validating.value = false
    return
  }
  validating.value = true
  void validateFlow(value).then(() => {
    if (generation === validationGeneration) validationError.value = null
  }).catch(error => {
    if (generation === validationGeneration) validationError.value = errorText(error)
  }).finally(() => {
    if (generation === validationGeneration) validating.value = false
  })
  if (editor.value === 'visual') {
    const renderGeneration = ++yamlGeneration
    void renderFlowYaml(value).then(yaml => {
      if (renderGeneration === yamlGeneration) yamlText.value = yaml
    }).catch(error => {
      if (renderGeneration === yamlGeneration) yamlError.value = errorText(error)
    })
  }
}, { deep: false })

onMounted(() => {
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
  if (yamlValidationTimer !== null) clearTimeout(yamlValidationTimer)
})
</script>

<template>
  <GcIsland class="flows-view" data-ui="agent-workspace.flows">
    <template v-if="phase === 'unavailable'">
      <GcButton @click="refresh">{{ FLOW_COPY.retry }}</GcButton>
    </template>
    <template v-else-if="phase === 'loading'">
      <div data-ui="flow.loading" />
    </template>
    <template v-else-if="record === null || draft === null">
      <header class="flows-head">
        <div><h2>{{ FLOW_COPY.title }}</h2><p>{{ FLOW_COPY.subtitle }}</p></div>
        <div class="flows-actions">
          <GcButton @click="importOpen = true">{{ FLOW_COPY.importYaml }}</GcButton>
          <GcButton variant="primary" data-ui="flow.new" @click="nameDialog = true">{{ FLOW_COPY.newFlow }}</GcButton>
        </div>
      </header>

      <div v-if="nameDialog" class="flows-dialog">
        <label>{{ FLOW_COPY.newFlowName }}<input v-model="newName" data-ui="flow.new-name"></label>
        <GcButton @click="nameDialog = false">{{ FLOW_COPY.cancel }}</GcButton>
        <GcButton variant="primary" :disabled="!newName.trim() || pending" data-ui="flow.create" @click="create">{{ FLOW_COPY.create }}</GcButton>
      </div>
      <div v-if="importOpen" class="flows-dialog">
        <label>{{ FLOW_COPY.importText }}<textarea v-model="importText" data-ui="flow.import-text" /></label>
        <label>{{ FLOW_COPY.importFile }}<input type="file" accept=".yaml,.yml,text/yaml" @change="readImportFile"></label>
        <GcButton @click="importOpen = false">{{ FLOW_COPY.cancel }}</GcButton>
        <GcButton variant="primary" :disabled="!importText.trim() || pending" @click="importYaml">{{ FLOW_COPY.importYaml }}</GcButton>
      </div>
      <input v-model="query" type="search" class="flows-search" :aria-label="FLOW_COPY.search" :placeholder="FLOW_COPY.search">
      <GcEmptyState v-if="filteredSummaries.length === 0" icon="agents" :line="FLOW_COPY.emptyLibrary" />
      <div v-else class="flows-library">
        <article v-for="flow in filteredSummaries" :key="flow.id" class="flows-library-row" :data-flow="flow.id">
          <div><h3>{{ flow.name }}</h3><small>{{ flow.archived ? FLOW_COPY.archived : FLOW_COPY.active }} · v{{ flow.latest_version }}</small></div>
          <div class="flows-actions">
            <GcButton @click="openFlow(flow.id)">{{ FLOW_COPY.open }}</GcButton>
            <GcButton @click="duplicate(flow.id)">{{ FLOW_COPY.duplicate }}</GcButton>
            <GcButton @click="setArchived(flow.id, !flow.archived)">{{ flow.archived ? FLOW_COPY.restore : FLOW_COPY.archive }}</GcButton>
          </div>
        </article>
      </div>
    </template>
    <template v-else>
      <header class="flows-head">
        <div class="flows-title"><div class="flows-breadcrumb">
          <button type="button" @click="back">{{ FLOW_COPY.back }}</button><span>/</span><h2>{{ draft.name }}</h2>
          <small v-if="dirty">{{ FLOW_COPY.changesUnsaved }}</small>
        </div><p>{{ FLOW_COPY.subtitle }}</p></div>
        <nav class="flows-tabs">
          <button v-for="item in FLOW_TABS" :key="item" type="button"
            :aria-current="tab === item ? 'page' : undefined" :data-ui="`flow.tab.${item}`" @click="tab = item">
            {{ FLOW_COPY[item] }}
          </button>
        </nav>
      </header>

      <div v-if="tab === 'overview'" class="flows-page flows-overview">
        <section class="flows-card flows-graph-card">
          <div class="flows-overview-canvas" :style="{ height: `${routeFlow(canvasGraph).height + FLOW_CANVAS.fitPadding}px` }"><GcNodeCanvas :graph="canvasGraph" mode="view" :selected-id="null" @select="selectedNodeId = $event" /></div>
        </section>
        <div class="flows-overview-grid">
          <section v-if="record.versions.length > 0" class="flows-card flows-start">
            <h3>{{ FLOW_COPY.startExecution }}</h3>
            <div class="flows-form-grid">
              <label>{{ FLOW_COPY.packageTitle }}<input v-model="packageTitle" :aria-label="FLOW_COPY.packageTitle"></label>
              <label>{{ FLOW_COPY.packageBrief }}<textarea v-model="packageBrief" :aria-label="FLOW_COPY.packageBrief" /></label>
              <label class="flows-form-wide">{{ FLOW_COPY.packagePlan }}<textarea v-model="packagePlan" :aria-label="FLOW_COPY.packagePlan" /></label>
            </div>
            <GcButton variant="primary" data-ui="flow.start-execution"
              :disabled="!repositoryPath || !targetBranch || !packageTitle.trim() || !packageBrief.trim() || checkpointPending"
              @click="startExecution">{{ FLOW_COPY.startExecution }}</GcButton>
          </section>
          <section class="flows-card flows-latest">
            <h3>{{ FLOW_COPY.latestExecution }}</h3>
            <GcButton v-if="latestExecution" data-ui="flow.latest-execution" @click="openExecution(latestExecution.id)">{{ latestExecution.id }} · {{ visibleFlowState(latestExecution.state) }}</GcButton>
            <GcEmptyState v-else-if="!runUnavailable && executionList.phase !== 'unavailable'" icon="agents" :line="FLOW_COPY.noExecution" />
          </section>
        </div>
      </div>
      <div v-else-if="tab === 'runs'" class="flows-page">
    <aside class="agents-flow-list flows-card" data-ui="flow.run-ledger">
      <h4>{{ AGENT_WORKBENCH_COPY.runLedger }}</h4>
      <button v-for="run in runs" :key="run.runId" type="button"
        :class="{ selected: showRun && runId === run.runId }"
        :aria-pressed="showRun && runId === run.runId"
        @click="emit('selectRun', run.runId)">
        {{ runTitle(run) }}<small>{{ run.runId }}</small>
      </button>
      <p v-if="runs?.length === 0">
        {{ runsPhase === 'ready' ? AGENT_WORKBENCH_COPY.noRuns : '' }}
      </p>
    </aside>
    <section v-if="showRun && runId && selectedExecution === null && (runInCurrentFlow || recordedRun || runHistoryPhase === 'loading')" class="flows-run flows-card" data-ui="flow.selected-run">
      <h3>{{ FLOW_COPY.selectedRun }} · {{ runId }}</h3>
      <GcButton v-if="runs?.some(run => run.runId === runId)" size="row"
        data-ui="agent-workspace.flows.open-workbench" @click="emit('openWorkbench')">
        {{ AGENT_WORKBENCH_COPY.openWorkbench }}
      </GcButton>
      <p v-if="!runUnavailable && executionList.phase !== 'unavailable'">{{ FLOW_COPY.runUnlinked }}</p>
      <div v-if="runUnavailable" />
      <GcEmptyState v-else-if="runHistoryPhase === 'loading'" icon="spinner" :line="AGENT_WORKSPACE_COPY.loading" />
      <div v-else-if="executionList.phase === 'unavailable' && !recordedRun" />
      <template v-else-if="recordedRun">
        <div v-if="executionList.phase === 'unavailable'" />
        <p>{{ FLOW_COPY.runState }} · {{ visibleFlowState(recordedRun.run.state) }}</p>
        <h4>{{ FLOW_COPY.executionPath }}</h4>
        <GcEmptyState v-if="recordedRun.steps.length === 0" icon="agents" :line="FLOW_COPY.noRecordedSteps" />
        <ol v-else data-ui="flow.run-steps">
          <li v-for="step in recordedRun.steps" :key="step.sequence">
            {{ step.sequence }} · {{ step.kind }} · {{ visibleFlowState(step.state) }} · {{ FLOW_COPY.attempt }} {{ step.attempt }}
          </li>
        </ol>
        <h4>{{ FLOW_COPY.receipts }}</h4>
        <div v-if="busReceiptsPhase === 'unavailable' || busReceiptsPhase === 'idle'" />
        <GcEmptyState v-else-if="busReceiptsPhase === 'ready' && busReceipts.length === 0" icon="agents" :line="FLOW_COPY.noReceipts" />
        <ul v-else-if="busReceiptsPhase === 'ready'" data-ui="flow.run-receipts">
          <li v-for="receipt in busReceipts" :key="receipt.id">
            {{ receipt.recipient }} · {{ AGENT_BUS_COPY.deliveryState[receipt.state] }}
          </li>
        </ul>
        <h4>{{ FLOW_COPY.artifacts }}</h4>
        <GcEmptyState v-if="recordedRun.artifacts.length === 0" icon="file" :line="FLOW_COPY.noArtifacts" />
        <ul v-else data-ui="flow.run-artifacts">
          <li v-for="artifact in recordedRun.artifacts" :key="artifact.id">
            {{ artifact.kind }} · {{ artifact.id }} · {{ artifact.sizeBytes }} {{ FLOW_COPY.bytes }}
          </li>
        </ul>
      </template>
      <section class="agents-receipts">
        <h4>{{ AGENT_WORKSPACE_COPY.workspaceReceipts }}</h4>
        <p>{{ AGENT_WORKSPACE_COPY.workspaceReceiptsScope }}</p>
        <p v-if="workspaceReceiptsPhase === 'loading'">{{ AGENT_WORKSPACE_COPY.receiptsLoading }}</p>
        <p v-else-if="workspaceReceipts.length === 0">{{ AGENT_WORKSPACE_COPY.noReceipts }}</p>
        <ul v-else data-ui="agent-workspace.flows.receipts">
          <li v-for="entry in workspaceReceipts" :key="entry.message.id">
            {{ entry.message.threadId }} · {{ entry.message.kind }}
            <span v-if="entry.delivery"> · {{ entry.delivery.recipient }} · {{ AGENT_BUS_COPY.deliveryState[entry.delivery.state] }}</span>
            <span v-for="receipt in entry.receipts" :key="receipt.id">
              · {{ receipt.recipient }} · {{ AGENT_BUS_COPY.deliveryState[receipt.state] }}
            </span>
          </li>
        </ul>
      </section>
    </section>

        <h3>{{ FLOW_COPY.executions }}</h3>
        <GcEmptyState v-if="!runUnavailable && executionList.phase !== 'unavailable' && availableExecutions.length === 0 && selectedExecution === null" icon="agents" :line="FLOW_COPY.noExecution" />
        <div v-if="!runUnavailable && (availableExecutions.length > 0 || selectedExecution !== null)" class="flows-executions"
          :class="{ 'flows-executions--opened': executionList.phase !== 'available' }" data-ui="flow.executions">
          <nav v-if="executionList.phase === 'available'" class="flows-execution-list">
            <button v-for="execution in availableExecutions" :key="execution.id" type="button" :data-execution="execution.id"
              :aria-current="selectedExecutionId === execution.id ? 'true' : undefined" @click="openExecution(execution.id)">
            {{ execution.id }} · {{ FLOW_COPY.version }} {{ execution.version }} · {{ visibleFlowState(execution.state) }}
            </button>
          </nav>
          <template v-if="selectedExecution">
            <div class="flows-execution-canvas" data-ui="flow.execution-canvas">
              <GcNodeCanvas :graph="canvasGraph" mode="view" :selected-id="selectedNodeId" @select="selectedNodeId = $event"
                @approve="actOnCheckpoint('approve', $event)" @reject="actOnCheckpoint('reject', $event)" />
            </div>
            <aside class="flows-execution-panel" data-ui="flow.execution-panel">
              <h4>{{ FLOW_COPY.nodeData }}</h4>
              <GcEmptyState v-if="!selectedExecutionNode" icon="file" :line="FLOW_COPY.noExecutionData" />
              <template v-else>
          <strong>{{ selectedExecutionNode.nodeId }} · {{ visibleFlowState(selectedExecutionNode.state) }}</strong>
                <h5>{{ FLOW_COPY.inputPackage }}</h5>
                <p>{{ selectedExecution.package.title }}</p>
                <p>{{ selectedExecution.package.brief }}</p>
                <h5>{{ FLOW_COPY.agentRuns }}</h5>
                <ul><li v-for="id in selectedExecutionNode.agentRunIds" :key="id"><button type="button" @click="emit('openRun', id as AgentRunId)">{{ id }}</button></li></ul>
                <h5>{{ FLOW_COPY.localPullRequests }}</h5>
                <ul><li v-for="id in selectedExecutionNode.localPullRequestIds" :key="id">{{ id }}</li></ul>
                <h5>{{ FLOW_COPY.reviewVerdicts }}</h5>
                <ul><li v-for="(verdict, index) in selectedExecutionNode.reviewVerdicts" :key="index">{{ verdict }}</li></ul>
                <h5>{{ FLOW_COPY.gateResults }}</h5>
                <ul><li v-for="(gate, index) in selectedExecutionNode.gateResults" :key="index">{{ gate }}</li></ul>
                <h5>{{ FLOW_COPY.eventTimeline }}</h5>
                <ol><li v-for="event in selectedExecutionEvents" :key="event.sequence">{{ event.sequence }} · {{ visibleFlowState(event.state) }} · {{ visibleFlowState(event.outcome) }}</li></ol>
                <div v-if="selectedExecution.currentNodeId === selectedExecutionNode.nodeId
                  && !['completed', 'rejected', 'stopped'].includes(selectedExecution.state)" class="flows-actions">
                  <GcButton v-if="canResumeExecution(selectedExecution)" :disabled="checkpointPending" data-ui="flow.checkpoint-resume" @click="actOnCheckpoint('approve', selectedExecutionNode.nodeId)">{{ FLOW_COPY.resume }}</GcButton>
                  <template v-else-if="['waiting_review', 'waiting_delivery', 'waiting_gate_retry'].includes(selectedExecution.state)">
                    <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-approve" @click="actOnCheckpoint('approve', selectedExecutionNode.nodeId)">{{ FLOW_COPY.approve }}</GcButton>
                    <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-reject" @click="actOnCheckpoint('reject', selectedExecutionNode.nodeId)">{{ FLOW_COPY.reject }}</GcButton>
                  </template>
                  <GcButton :disabled="checkpointPending" data-ui="flow.checkpoint-stop" @click="actOnCheckpoint('stop', selectedExecutionNode.nodeId)">{{ FLOW_COPY.stop }}</GcButton>
                </div>
              </template>
            </aside>
          </template>
        </div>
      </div>
      <div v-else-if="tab === 'versions'" class="flows-page">
        <h3>{{ FLOW_COPY.versions }}</h3>
        <GcEmptyState v-if="record.versions.length === 0" icon="file" :line="FLOW_COPY.noVersions" />
        <article v-for="version in record.versions" :key="version.number" class="flows-version">
          <div><strong>{{ FLOW_COPY.version }} {{ version.number }}</strong><small>{{ version.definition.nodes.length }} {{ FLOW_COPY.nodes }} · {{ version.definition.edges.length }} {{ FLOW_COPY.connections }}</small></div>
          <div class="flows-version-actions"><GcButton @click="copyVersion(version.number)">{{ FLOW_COPY.copyToDraft }}</GcButton>
          <GcButton @click="showVersionYaml(version.number)">{{ FLOW_COPY.viewYaml }}</GcButton></div>
          <pre v-if="versionYaml[version.number]">{{ versionYaml[version.number] }}</pre>
        </article>
      </div>
      <div v-else-if="tab === 'simulations'" class="flows-editor">
        <div class="flows-simulation-bar">
          <p>{{ FLOW_COPY.simulationNoWorkers }}</p>
          <label v-for="node in branchingNodes" :key="node.id">{{ node.label }}
            <select v-model="choices[node.id]">
              <option disabled value="">{{ FLOW_COPY.chooseOutcome }}</option>
              <option v-for="outcome in nodeType(node.type)?.outcomes ?? []" :key="outcome" :value="outcome">{{ outcome }}</option>
            </select>
          </label>
          <GcButton variant="primary" :disabled="!canSaveVersion" data-ui="flow.simulate" @click="runSimulation">{{ FLOW_COPY.simulationRun }}</GcButton>
        </div>
        <GcNodeCanvas :graph="canvasGraph" mode="view" :selected-id="currentEvent?.node_id ?? null" />
        <div class="flows-stepper">
          <GcEmptyState v-if="!simulation" icon="agents" :line="FLOW_COPY.simulationEmpty" />
          <template v-else>
            <GcButton :disabled="simulationStep === 0" @click="simulationStep -= 1">{{ FLOW_COPY.previous }}</GcButton>
            <span data-ui="flow.simulation-step">{{ FLOW_COPY.step }} {{ simulationStep + 1 }} / {{ simulationEvents.length }} · {{ currentEvent?.node_id }} · {{ visibleFlowState(currentEvent?.outcome) }}</span>
            <GcButton :disabled="simulationStep >= simulationEvents.length - 1" @click="simulationStep += 1">{{ FLOW_COPY.next }}</GcButton>
          </template>
        </div>
      </div>
      <div v-else class="flows-editor">
        <div class="flows-editor-bar">
          <div class="flows-actions">
            <div class="flows-segmented" role="group" :aria-label="FLOW_COPY.editorMode">
              <button type="button" :aria-pressed="editor === 'visual'" data-ui="flow.editor.visual" @click="switchEditor('visual')">{{ FLOW_COPY.visual }}</button>
              <button type="button" :aria-pressed="editor === 'yaml'" data-ui="flow.editor.yaml" @click="switchEditor('yaml')">{{ FLOW_COPY.yaml }}</button>
            </div>
            <button type="button" class="flows-icon-button" :title="FLOW_COPY.undo" :aria-label="FLOW_COPY.undo" :disabled="past.length === 0" data-ui="flow.undo" @click="undo">↶</button>
            <button type="button" class="flows-icon-button" :title="FLOW_COPY.redo" :aria-label="FLOW_COPY.redo" :disabled="future.length === 0" data-ui="flow.redo" @click="redo">↷</button>
          </div>
          <div class="flows-actions">
            <GcButton :disabled="pending" data-ui="flow.save-draft" @click="saveDraft">{{ FLOW_COPY.saveDraft }}</GcButton>
            <GcButton variant="primary" :disabled="!canSaveVersion" data-ui="flow.save-version" @click="saveVersion">{{ FLOW_COPY.saveVersion }}</GcButton>
          </div>
        </div>
        
        <div v-if="editor === 'visual'" class="flows-visual">
          <GcNodeCanvas :graph="canvasGraph" mode="edit" :selected-id="selectedNodeId"
            @select="selectedNodeId = $event" @move="moveNodes" @connect="connect" @delete-edge="deleteEdge"
            @delete-nodes="deleteNodes" @insert="insertNode" @copy="copyNodes" @paste="pasteNodes"
            @duplicate="duplicateNodes" @undo="undo" @redo="redo" @layout="autoLayout" @focus="focusInspector" />
          <aside class="flows-inspector">
            <h3>{{ FLOW_COPY.inspector }}</h3>
            <GcEmptyState v-if="!selectedNode" icon="file" :line="FLOW_COPY.noNode" />
            <template v-else>
              <strong>{{ selectedNode.type }}</strong>
              <label>{{ FLOW_COPY.nodeLabel }}<input ref="labelInput" :value="selectedNode.label" data-ui="flow.node-label" @change="setNodeLabel(($event.target as HTMLInputElement).value)"></label>
              <template v-if="selectedNode.type === 'agents.run'">
                <label>{{ FLOW_COPY.role }}<input :value="selectedNode.settings?.role ?? ''" @change="setNodeSetting('role', ($event.target as HTMLInputElement).value)"></label>
                <label>{{ FLOW_COPY.provider }}<select :value="selectedNode.settings?.provider ?? ''" @change="setNodeSetting('provider', ($event.target as HTMLSelectElement).value)">
                  <option v-for="provider in FLOW_PROVIDERS" :key="provider" :value="provider">{{ provider }}</option>
                </select></label>
                <label>{{ FLOW_COPY.concurrency }}<input type="number" min="1" :max="draft.limits.max_parallel_agents" :value="selectedNode.settings?.concurrency ?? FLOW_DEFAULT_CONCURRENCY" @change="setNodeSetting('concurrency', ($event.target as HTMLInputElement).value)"></label>
                <label>{{ FLOW_COPY.workspace }}<select :value="selectedNode.settings?.workspace ?? FLOW_WORKSPACE" @change="setNodeSetting('workspace', ($event.target as HTMLSelectElement).value)"><option :value="FLOW_WORKSPACE">{{ FLOW_WORKSPACE }}</option></select></label>
              </template>
              <label v-if="selectedNode.type === 'control.retry'">{{ FLOW_COPY.maxAttempts }}<input type="number" min="1" :max="FLOW_MAX_RETRIES" :value="selectedNode.settings?.max_attempts ?? FLOW_DEFAULT_RETRIES" @change="setNodeSetting('max_attempts', ($event.target as HTMLInputElement).value)"></label>
              <div v-if="nodeProblems(selectedNode, draft).length" class="flows-validation">
                <h4>{{ FLOW_COPY.validation }}</h4>
                <p v-for="problem in nodeProblems(selectedNode, draft)" :key="problem">{{ problem }}</p>
              </div>
            </template>
            <div class="flows-limits">
              <label>{{ FLOW_COPY.maxParallelAgents }}<input type="number" min="1" :max="FLOW_MAX_PARALLEL_AGENTS" :value="draft.limits.max_parallel_agents" @change="edit(definition => { definition.limits.max_parallel_agents = Number(($event.target as HTMLInputElement).value) })"></label>
              <label>{{ FLOW_COPY.maxSteps }}<input type="number" min="1" :max="FLOW_MAX_STEPS" :value="draft.limits.max_steps" @change="edit(definition => { definition.limits.max_steps = Number(($event.target as HTMLInputElement).value) })"></label>
            </div>
          </aside>
        </div>
        <div v-else class="flows-yaml">
          <GcFlowYamlEditor v-model="yamlText" :error-line="yamlErrorLine" />

          <GcButton variant="primary" data-ui="flow.yaml-apply" @click="applyYaml">{{ FLOW_COPY.applyYaml }}</GcButton>
        </div>
      </div>
    </template>
  </GcIsland>
</template>

<style scoped>
.flows-view { display: flex; flex-direction: column; height: 100%; min-height: 0; overflow: hidden; }
.agents-flow-list { overflow: auto; padding: var(--gc-size-12); }
.flows-run { margin-block: var(--gc-size-12); }
.agents-flow-list h4, .agents-receipts h4 { font-size: var(--gc-size-13); font-weight: 650; margin-bottom: var(--gc-size-12); }
.agents-flow-list button { display: inline-grid; gap: var(--gc-size-4); min-width: var(--gc-size-180); max-width: var(--gc-size-260); text-align: left; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); margin-right: var(--gc-size-6); }
.agents-flow-list button.selected { border-color: var(--gc-ac); background: var(--gc-acbg); }
.agents-flow-list small { color: var(--gc-tx3); }
.agents-receipts { border-top: var(--gc-size-1) solid var(--gc-bd); padding-top: var(--gc-size-16); }
.agents-receipts p, .agents-receipts li { margin: var(--gc-size-6) 0; color: var(--gc-tx2); }
.flows-head { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-head h2 { font-size: var(--gc-size-18); font-weight: 650; }
.flows-head p, .flows-breadcrumb small { color: var(--gc-tx3); font-size: var(--gc-size-12); }
.flows-breadcrumb { display: flex; align-items: center; gap: var(--gc-size-8); }
.flows-breadcrumb button { color: var(--gc-ac2); }
.flows-actions { display: flex; align-items: center; gap: var(--gc-size-8); }
.flows-tabs { display: flex; align-items: center; gap: var(--gc-size-4); }
.flows-tabs button { padding: var(--gc-size-8); border-bottom: var(--gc-size-2) solid transparent; color: var(--gc-tx2); }
.flows-tabs button[aria-current="page"] { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.flows-search { margin: var(--gc-size-16); padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); }
.flows-library { overflow: auto; padding: 0 var(--gc-size-16) var(--gc-size-16); }
.flows-library-row, .flows-version { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-library-row h3 { font-weight: 650; }
.flows-library-row small, .flows-version small { display: block; color: var(--gc-tx3); }
.flows-page { overflow: auto; padding: var(--gc-size-16); }
.flows-page h3 { margin-block: var(--gc-size-16) var(--gc-size-8); font-weight: 650; }
.flows-overview-canvas { display: flex; min-height: var(--gc-size-300); width: 100%; overflow: hidden; }
.flows-editor { display: flex; flex: 1; flex-direction: column; min-height: 0; }
.flows-editor-bar, .flows-simulation-bar, .flows-stepper { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-8) var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-simulation-bar p { color: var(--gc-tx2); font-size: var(--gc-size-12); }
.flows-simulation-bar label { display: flex; align-items: center; gap: var(--gc-size-4); font-size: var(--gc-size-12); }
.flows-simulation-bar select { padding: var(--gc-size-4); border: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); }
.flows-visual { display: flex; flex: 1; min-height: 0; }
.flows-inspector { width: var(--gc-size-280); overflow: auto; padding: var(--gc-size-16); border-left: var(--gc-size-1) solid var(--gc-bd); }
.flows-inspector h3 { margin-bottom: var(--gc-size-12); font-weight: 650; }
.flows-inspector label, .flows-limits label { display: grid; gap: var(--gc-size-4); margin: var(--gc-size-12) 0; color: var(--gc-tx2); font-size: var(--gc-size-12); }
.flows-inspector input, .flows-inspector select, .flows-dialog input, .flows-dialog textarea { width: 100%; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-panel); color: var(--gc-tx); }
.flows-limits { margin-top: var(--gc-size-24); border-top: var(--gc-size-1) solid var(--gc-bd); }
.flows-yaml { display: flex; flex: 1; flex-direction: column; gap: var(--gc-size-8); min-height: 0; padding: var(--gc-size-12); }

.flows-yaml button { align-self: flex-end; }
.flows-error, .flows-validation { padding: var(--gc-size-8) var(--gc-size-12); color: var(--gc-red); background: var(--gc-panel); }
.flows-version { flex-wrap: wrap; }
.flows-version pre { flex-basis: 100%; overflow: auto; white-space: pre-wrap; }
.flows-dialog { display: flex; align-items: end; gap: var(--gc-size-8); padding: var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-dialog label { flex: 1; }
.flows-dialog textarea { min-height: var(--gc-size-120); }
.flows-executions { display: grid; grid-template-columns: var(--gc-size-150) minmax(0, 1fr) var(--gc-size-280); min-height: var(--gc-size-300); height: calc(100% - var(--gc-size-48)); border: var(--gc-size-1) solid var(--gc-bd); }
.flows-executions--opened { grid-template-columns: minmax(0, 1fr) var(--gc-size-280); }
.flows-execution-list, .flows-execution-panel { overflow: auto; border-right: var(--gc-size-1) solid var(--gc-bd); padding: var(--gc-size-8); }
.flows-execution-list button { display: block; width: 100%; padding: var(--gc-size-8); text-align: left; overflow-wrap: anywhere; }
.flows-execution-list button[aria-current="true"] { color: var(--gc-ac2); background: var(--gc-acbg); }
.flows-execution-canvas { display: flex; min-width: 0; min-height: 0; }
.flows-execution-panel { border-right: 0; border-left: var(--gc-size-1) solid var(--gc-bd); overflow-wrap: anywhere; }
.flows-execution-panel h4, .flows-execution-panel h5 { margin: var(--gc-size-12) 0 var(--gc-size-8); font-weight: 650; }
.flows-execution-panel li { margin: var(--gc-size-4) 0; font-size: var(--gc-size-12); }
.flows-start { display: grid; gap: var(--gc-size-12); align-content: start; }
.flows-start label { display: grid; gap: var(--gc-size-4); }
.flows-start input, .flows-start textarea { padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-panel); color: var(--gc-tx); }
.flows-title { display: grid; gap: var(--gc-size-4); min-width: 0; }
.flows-title p { white-space: normal; }
.flows-head { flex: none; flex-wrap: wrap; align-items: flex-start; }
.flows-overview { display: grid; align-content: start; gap: var(--gc-size-16); }
.flows-card { min-width: 0; padding: var(--gc-size-16); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); }
.flows-graph-card { overflow: auto; }
.flows-overview-grid { display: grid; grid-template-columns: minmax(0, 2fr) minmax(var(--gc-size-260), 1fr); gap: var(--gc-size-16); align-items: start; }
.flows-form-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--gc-size-12); }
.flows-form-wide { grid-column: 1 / -1; }
.flows-start input, .flows-start textarea { width: 100%; min-width: 0; }
.flows-start textarea { min-height: var(--gc-size-96); }
.flows-start button { justify-self: start; }
.flows-latest { display: grid; gap: var(--gc-size-8); }
.flows-version-actions { display: flex; gap: var(--gc-size-8); margin-left: auto; }
.flows-segmented { display: flex; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); overflow: hidden; }
.flows-segmented button { padding: var(--gc-size-6) var(--gc-size-12); }
.flows-segmented button[aria-pressed="true"] { background: var(--gc-acbg); color: var(--gc-ac2); }
.flows-icon-button { display: grid; place-items: center; min-width: var(--gc-size-32); min-height: var(--gc-size-32); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); }
.flows-icon-button:disabled { color: var(--gc-tx3); }
.flows-simulation-bar { flex-wrap: wrap; }
.flows-stepper { flex: none; min-height: var(--gc-size-56); }
@media (max-width: 900px) { .flows-overview-grid, .flows-form-grid { grid-template-columns: 1fr; } }
</style>
