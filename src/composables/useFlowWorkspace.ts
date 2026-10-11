import GcTextInput from '@/components/atoms/GcTextInput.vue'

import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, toRaw, watch, type InjectionKey } from 'vue'
import {
  FlowApiError, approveFlowExecution, archiveFlow, createFlow, duplicateFlow, exportFlowYaml, getFlow,
  getFlowExecution, getFlowExecutionForRun,
  importFlowYaml, listFlowExecutions, listFlows, parseFlowYaml, rejectFlowExecution, renderFlowYaml, restoreFlow,
  startFlowExecution, stopFlowExecution,
  saveFlowDraft, saveFlowVersion, simulateFlow, validateFlow,
} from '@/api/flows'
import { listRecentBusInbox } from '@/api/agentBus'
import { layoutFlow } from '@/composables/flowLayout'
import {
  FLOW_BUILTIN_ID, FLOW_CANVAS, FLOW_COPY, FLOW_DEFAULT_CONCURRENCY, FLOW_DEFAULT_ROLE,
  FLOW_DEFAULT_RETRIES, FLOW_DUPLICATE_SUFFIX, FLOW_EXECUTION_POLL_MS, FLOW_ID_PREFIX,
  FLOW_DELIVERY_INTEGRATE,
  FLOW_MAX_POSITION, FLOW_MAX_RETRIES, FLOW_NODE_TYPES,
  FLOW_MAX_YAML_BYTES, FLOW_YAML_VALIDATION_DELAY_MS, FLOW_PROVIDERS, FLOW_VALIDATION_COPY, FLOW_WORKSPACE,
  FLOW_FAILURE_STATES,
} from '@/constants/flows'
import { AGENT_BUS_PAGE_LIMIT } from '@/constants/agentBus'
import type {
  AgentRunDetail, AgentRunId, BusConversationEntry, BusConversationReceipt, BusPrincipalId,
  FlowDefinition, FlowExecution, FlowNodeType, FlowRecord, FlowSimulation, FlowSummary,
} from '@/types/generated/bindings'
import type { NodeCanvasGraph, NodeCanvasNode } from '@/types/nodeCanvas'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'

type FlowTab = 'overview' | 'designer' | 'runs' | 'simulations' | 'versions'
type FlowNode = FlowDefinition['nodes'][number]
type FlowEdge = FlowDefinition['edges'][number]
type Phase = 'loading' | 'ready' | 'unavailable'
type ExecutionListState = { phase: 'loading' }
  | { phase: 'available'; executions: FlowExecution[] }
  | { phase: 'unavailable'; reason: string }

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
watch(runUnavailable, value => {
  if (value) backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: props.repositoryPath,
    subject: FLOW_COPY.title, identityKey: 'run-history' }, FLOW_COPY.runUnavailable, null)
})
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
function canResumeExecution(execution: FlowExecution): boolean {
  if (execution.state === 'interrupted') return true
  if (execution.state !== 'unavailable') return false
  const node = execution.definition.nodes.find(item => item.id === execution.currentNodeId)
  return node?.type === FLOW_DELIVERY_INTEGRATE
    && execution.events.some(event => event.nodeId === node.id && event.state === 'waiting' && event.outcome === 'passed')
}
const activeDefinition = computed(() => tab.value === 'simulations' && simulation.value !== null
    ? simulation.value.definition : draft.value)
const canvasGraph = computed<NodeCanvasGraph>(() => {
  const definition = activeDefinition.value
  if (definition === null) return { nodes: [], edges: [] }
  const completed = new Set(simulationEvents.value.slice(0, simulationStep.value).map(event => event.node_id))
  const current = tab.value === 'simulations' ? currentEvent.value : null
  const latestExecution = tab.value === 'overview'
    ? selectedExecution.value?.flowId === definition.id ? selectedExecution.value
      : availableExecutions.value.filter(execution => execution.flowId === definition.id)
        .sort((left, right) => right.createdAtMs - left.createdAtMs)[0]
    : undefined
  const nodes: NodeCanvasNode[] = definition.nodes.map(node => {
    const type = nodeType(node.type)
    const problems = tab.value === 'designer' ? nodeProblems(node, definition) : []
    const runState = latestExecution?.nodes.find(item => item.nodeId === node.id)?.state
    return {
      id: node.id,
      label: node.label,
      subtitle: type?.type ?? node.type,
      icon: type?.icon ?? '?',
      x: node.position.x,
      y: node.position.y,
      state: runState === 'completed' ? 'done' : runState === 'needs_attention' ? 'attention'
        : runState ?? (current?.node_id === node.id ? 'waiting' : completed.has(node.id) ? 'done' : 'idle'),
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
    taken: tab.value === 'simulations' && simulationEvents.value.slice(0, simulationStep.value + 1)
        .some(event => event.node_id === edge.from && event.outcome === edge.outcome),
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
  const targetBranch = props.targetBranch
  const title = packageTitle.value.trim()
  const brief = packageBrief.value.trim()
  if (flow === null || version === undefined || repositoryPath === null || repositoryPath === undefined
    || targetBranch === null || targetBranch === undefined || !title || checkpointPending.value) return
  const plan = packagePlan.value.split('\n').map(line => line.trim()).filter(Boolean)
  checkpointPending.value = true
  operationError.value = null
  executionPoll = setInterval(() => { void refreshExecutions(flow.summary.id) }, FLOW_EXECUTION_POLL_MS)
  void backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'flows', repoPath: repositoryPath, subject: flow.summary.name },
    () => startFlowExecution(flow.summary.id, version, {
      repositoryPath, targetBranch, title, brief, plan: plan.length > 0 ? plan : null,
    })).then(execution => {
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

  return {
    props, phase, record, draft, query, tab, inspectorOpenByTab, editor, selectedNodeId, labelInput,
    nameDialog, newName, importOpen, importText, yamlText, yamlErrorLine, pending,
    versionYaml, choices, simulation, selectedExecutionId,
    packageTitle, runModalOpen, packageBrief, packagePlan, checkpointPending, simulationStep,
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
