<script setup lang="ts">
import { computed, nextTick, onMounted, ref, toRaw, watch } from 'vue'
import {
  FlowApiError, archiveFlow, createFlow, duplicateFlow, exportFlowYaml, getFlow,
  importFlowYaml, listFlows, parseFlowYaml, renderFlowYaml, restoreFlow,
  saveFlowDraft, saveFlowVersion, simulateFlow, validateFlow,
} from '@/api/flows'
import { listRecentBusInbox } from '@/api/agentBus'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import {
  FLOW_BUILTIN_ID, FLOW_CANVAS, FLOW_COPY, FLOW_DEFAULT_CONCURRENCY, FLOW_DEFAULT_ROLE,
  FLOW_DEFAULT_RETRIES, FLOW_DUPLICATE_SUFFIX, FLOW_ID_PREFIX,
  FLOW_MAX_PARALLEL_AGENTS, FLOW_MAX_POSITION, FLOW_MAX_RETRIES, FLOW_MAX_STEPS, FLOW_NODE_TYPES,
  FLOW_MAX_YAML_BYTES, FLOW_PROVIDERS, FLOW_TABS, FLOW_VALIDATION_COPY, FLOW_WORKSPACE,
} from '@/constants/flows'
import { AGENT_BUS_COPY, AGENT_BUS_PAGE_LIMIT } from '@/constants/agentBus'
import { AGENT_RUN_COPY, AGENT_RUN_SHORT_ID_LENGTH, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY } from '@/constants/agentRuns'
import type {
  AgentRun, AgentRunDetail, AgentRunId, BusConversationEntry, BusConversationReceipt, BusPrincipalId, FlowDefinition, FlowNodeType, FlowRecord, FlowSimulation, FlowSummary,
} from '@/types/generated/bindings'
import type { NodeCanvasGraph, NodeCanvasNode } from '@/types/nodeCanvas'

type FlowTab = 'overview' | 'designer' | 'runs' | 'simulations' | 'versions'
type FlowNode = FlowDefinition['nodes'][number]
type FlowEdge = FlowDefinition['edges'][number]
type Phase = 'loading' | 'ready' | 'unavailable'

const props = defineProps<{
  runs?: AgentRun[]
  runsPhase?: 'idle' | 'loading' | 'ready' | 'repositoryUnavailable' | 'error'
  runId?: AgentRunId | null
  runDetail?: AgentRunDetail | null
  runHistoryPhase?: 'loading' | 'ready' | 'unavailable' | 'error'
  runSelectionUnavailable?: boolean
  showRun?: boolean
  busPrincipalId?: BusPrincipalId | null
  workspaceReceipts?: BusConversationEntry[]
  workspaceReceiptsPhase?: 'idle' | 'loading' | 'ready' | 'unavailable' | 'error'
}>()
const emit = defineEmits<{
  selectRun: [runId: AgentRunId]
  openWorkbench: []
}>()
const workspaceReceipts = computed(() => props.workspaceReceipts?.filter(row => row.delivery !== null || row.receipts.length > 0) ?? [])

function runTitle(run: AgentRun): string {
  return run.displayName ?? AGENT_WORKBENCH_COPY.runTitle(
    AGENT_WORKBENCH_COPY.runKinds[run.kind], run.runId.slice(0, AGENT_RUN_SHORT_ID_LENGTH))
}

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
const operationError = ref<string | null>(null)
const validationError = ref<string | null>(null)
const validating = ref(false)
const pending = ref(false)
const versionYaml = ref<Record<number, string>>({})
const choices = ref<Record<string, string>>({})
const simulation = ref<FlowSimulation | null>(null)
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
const runUnavailable = computed(() => props.showRun && props.runId !== null && props.runId !== undefined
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
    busReceiptsPhase.value = 'ready'
  }).catch(() => {
    if (generation === busReceiptGeneration) busReceiptsPhase.value = 'unavailable'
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
const activeDefinition = computed(() => tab.value === 'simulations' && simulation.value !== null
  ? simulation.value.definition : draft.value)
const canvasGraph = computed<NodeCanvasGraph>(() => {
  const definition = activeDefinition.value
  if (definition === null) return { nodes: [], edges: [] }
  const completed = new Set(simulationEvents.value.slice(0, simulationStep.value).map(event => event.node_id))
  const current = tab.value === 'simulations' ? currentEvent.value : null
  const nodes: NodeCanvasNode[] = definition.nodes.map(node => {
    const type = nodeType(node.type)
    const problems = tab.value === 'designer' ? nodeProblems(node, definition) : []
    return {
      id: node.id,
      label: node.label,
      subtitle: type?.type ?? node.type,
      icon: type?.icon ?? '?',
      x: node.position.x,
      y: node.position.y,
      state: current?.node_id === node.id ? 'waiting' : completed.has(node.id) ? 'done' : 'idle',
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
  return { nodes, edges }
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
  } catch {
    summaries.value = []
    record.value = null
    draft.value = null
    phase.value = 'unavailable'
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
    draft.value = clone(loaded.draft)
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
  operationError.value = null
  tab.value = 'overview'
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
  clipboard.value = draft.value?.nodes.filter(node => ids.includes(node.id)).map(node => structuredClone(node)) ?? []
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
  return structuredClone(node)
}

function duplicateNodes(ids: string[]): void {
  copyNodes(ids)
  pasteNodes()
}

function autoLayout(): void {
  edit(definition => {
    definition.nodes.forEach((node, index) => {
      node.position.x = FLOW_CANVAS.fitPadding
        + (index % FLOW_CANVAS.layoutColumns) * (FLOW_CANVAS.nodeWidth + FLOW_CANVAS.nodeHorizontalGap)
      node.position.y = FLOW_CANVAS.fitPadding
        + Math.floor(index / FLOW_CANVAS.layoutColumns) * (FLOW_CANVAS.nodeHeight + FLOW_CANVAS.nodeVerticalGap)
    })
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
  try {
    const parsed = await parseFlowYaml(yamlText.value)
    if (parsed.id !== current.id) {
      yamlError.value = FLOW_VALIDATION_COPY.flow_identity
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

onMounted(() => { void refresh() })
</script>

<template>
  <GcIsland class="flows-view" data-ui="agent-workspace.flows">
    <aside class="agents-flow-list" data-ui="flow.run-ledger">
      <h4>{{ AGENT_WORKBENCH_COPY.runLedger }}</h4>
      <button v-for="run in runs" :key="run.runId" type="button"
        :class="{ selected: showRun && runId === run.runId }"
        :aria-pressed="showRun && runId === run.runId"
        @click="emit('selectRun', run.runId)">
        {{ runTitle(run) }}<small>{{ run.runId }}</small>
      </button>
      <p v-if="runs?.length === 0">
        {{ runsPhase === 'ready' ? AGENT_WORKBENCH_COPY.noRuns : AGENT_RUN_COPY.unavailable }}
      </p>
    </aside>
    <section v-if="showRun && runId && (record === null || tab === 'runs')" class="flows-page flows-run" data-ui="flow.selected-run">
      <h3>{{ FLOW_COPY.selectedRun }} · {{ runId }}</h3>
      <p>{{ FLOW_COPY.runUnlinked }}</p>
      <GcButton v-if="runs?.some(run => run.runId === runId)" size="row"
        data-ui="agent-workspace.flows.open-workbench" @click="emit('openWorkbench')">
        {{ AGENT_WORKBENCH_COPY.openWorkbench }}
      </GcButton>
      <GcEmptyState v-if="runUnavailable" icon="warning"
        :line="runSelectionUnavailable ? AGENT_WORKSPACE_COPY.selectedRunUnavailable : runHistoryPhase === 'error' ? AGENT_WORKSPACE_COPY.failed : AGENT_WORKSPACE_COPY.unavailable" />
      <GcEmptyState v-else-if="runHistoryPhase === 'loading'" icon="spinner" :line="AGENT_WORKSPACE_COPY.loading" />
      <template v-else-if="recordedRun">
        <p>{{ FLOW_COPY.runState }} · {{ recordedRun.run.state }}</p>
        <h4>{{ FLOW_COPY.executionPath }}</h4>
        <GcEmptyState v-if="recordedRun.steps.length === 0" icon="agents" :line="FLOW_COPY.noRecordedSteps" />
        <ol v-else data-ui="flow.run-steps">
          <li v-for="step in recordedRun.steps" :key="step.sequence">
            {{ step.sequence }} · {{ step.kind }} · {{ step.state }} · {{ FLOW_COPY.attempt }} {{ step.attempt }}
          </li>
        </ol>
        <h4>{{ FLOW_COPY.receipts }}</h4>
        <GcEmptyState v-if="busReceiptsPhase === 'unavailable' || busReceiptsPhase === 'idle'" icon="warning" :line="FLOW_COPY.receiptsUnavailable" />
        <GcEmptyState v-else-if="busReceiptsPhase === 'ready' && busReceipts.length === 0" icon="agents" :line="FLOW_COPY.noReceipts" />
        <ul v-else-if="busReceiptsPhase === 'ready'" data-ui="flow.run-receipts">
          <li v-for="receipt in busReceipts" :key="receipt.id">
            {{ receipt.recipient }} · {{ AGENT_BUS_COPY.deliveryState[receipt.state] }}
            <span v-if="receipt.refusalReason"> · {{ receipt.refusalReason }}</span>
          </li>
        </ul>
        <h4>{{ FLOW_COPY.artifacts }}</h4>
        <GcEmptyState v-if="recordedRun.artifacts.length === 0" icon="file" :line="FLOW_COPY.noArtifacts" />
        <ul v-else data-ui="flow.run-artifacts">
          <li v-for="artifact in recordedRun.artifacts" :key="artifact.id">
            {{ artifact.kind }} · {{ artifact.id }} · {{ artifact.sizeBytes }} {{ FLOW_COPY.bytes }}
          </li>
        </ul>
        <p v-if="recordedRun.nextStepSequence !== null || recordedRun.nextArtifactId !== null">
          {{ FLOW_COPY.partialRun }}
        </p>
      </template>
      <section class="agents-receipts">
        <h4>{{ AGENT_WORKSPACE_COPY.workspaceReceipts }}</h4>
        <p>{{ AGENT_WORKSPACE_COPY.workspaceReceiptsScope }}</p>
        <p v-if="workspaceReceiptsPhase === 'loading'">{{ AGENT_WORKSPACE_COPY.receiptsLoading }}</p>
        <p v-else-if="workspaceReceiptsPhase !== 'ready'">{{ AGENT_WORKSPACE_COPY.receiptsUnavailable }}</p>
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
    <template v-if="phase === 'unavailable'">
      <GcEmptyState icon="warning" :line="FLOW_COPY.unavailable" :detail="FLOW_COPY.unavailableDetail" />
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
      <p v-if="operationError" class="flows-error" role="alert">{{ operationError }}</p>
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
            <GcButton size="row" @click="openFlow(flow.id)">{{ FLOW_COPY.open }}</GcButton>
            <GcButton size="row" @click="duplicate(flow.id)">{{ FLOW_COPY.duplicate }}</GcButton>
            <GcButton size="row" @click="setArchived(flow.id, !flow.archived)">{{ flow.archived ? FLOW_COPY.restore : FLOW_COPY.archive }}</GcButton>
          </div>
        </article>
      </div>
    </template>
    <template v-else>
      <header class="flows-head">
        <div class="flows-breadcrumb">
          <button type="button" @click="back">{{ FLOW_COPY.back }}</button><span>/</span><h2>{{ draft.name }}</h2>
          <small v-if="dirty">{{ FLOW_COPY.changesUnsaved }}</small>
        </div>
        <nav class="flows-tabs">
          <button v-for="item in FLOW_TABS" :key="item" type="button"
            :aria-current="tab === item ? 'page' : undefined" :data-ui="`flow.tab.${item}`" @click="tab = item">
            {{ FLOW_COPY[item] }}
          </button>
        </nav>
      </header>
      <p v-if="operationError" class="flows-error" role="alert">{{ operationError }}</p>
      <div v-if="tab === 'overview'" class="flows-page">
        <p>{{ FLOW_COPY.subtitle }}</p>
        <div class="flows-overview-canvas"><GcNodeCanvas :graph="canvasGraph" mode="view" :selected-id="null" @select="selectedNodeId = $event" /></div>
        <h3>{{ FLOW_COPY.latestExecution }}</h3>
        <GcEmptyState icon="agents" :line="FLOW_COPY.noExecution" />
      </div>
      <div v-else-if="tab === 'runs'" class="flows-page">
        <GcEmptyState v-if="!showRun || !runId" icon="agents" :line="FLOW_COPY.runsEmpty" />
      </div>
      <div v-else-if="tab === 'versions'" class="flows-page">
        <h3>{{ FLOW_COPY.versions }}</h3>
        <GcEmptyState v-if="record.versions.length === 0" icon="file" :line="FLOW_COPY.noVersions" />
        <article v-for="version in record.versions" :key="version.number" class="flows-version">
          <div><strong>{{ FLOW_COPY.version }} {{ version.number }}</strong><small>{{ version.definition.nodes.length }} {{ FLOW_COPY.nodes }} · {{ version.definition.edges.length }} {{ FLOW_COPY.connections }}</small></div>
          <GcButton size="row" @click="copyVersion(version.number)">{{ FLOW_COPY.copyToDraft }}</GcButton>
          <GcButton size="row" @click="showVersionYaml(version.number)">{{ FLOW_COPY.viewYaml }}</GcButton>
          <pre v-if="versionYaml[version.number]">{{ versionYaml[version.number] }}</pre>
        </article>
      </div>
      <div v-else-if="tab === 'simulations'" class="flows-editor">
        <div class="flows-simulation-bar">
          <p>{{ FLOW_COPY.simulationNoWorkers }}</p>
          <label v-for="node in branchingNodes" :key="node.id">{{ node.label }}
            <select v-model="choices[node.id]">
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
            <span data-ui="flow.simulation-step">{{ FLOW_COPY.step }} {{ simulationStep + 1 }} / {{ simulationEvents.length }} · {{ currentEvent?.node_id }} · {{ currentEvent?.outcome }}</span>
            <GcButton :disabled="simulationStep >= simulationEvents.length - 1" @click="simulationStep += 1">{{ FLOW_COPY.next }}</GcButton>
          </template>
        </div>
      </div>
      <div v-else class="flows-editor">
        <div class="flows-editor-bar">
          <div class="flows-actions">
            <GcButton size="row" :disabled="editor === 'visual'" data-ui="flow.editor.visual" @click="switchEditor('visual')">{{ FLOW_COPY.visual }}</GcButton>
            <GcButton size="row" :disabled="editor === 'yaml'" data-ui="flow.editor.yaml" @click="switchEditor('yaml')">{{ FLOW_COPY.yaml }}</GcButton>
            <GcButton size="row" :disabled="past.length === 0" data-ui="flow.undo" @click="undo">{{ FLOW_COPY.undo }}</GcButton>
            <GcButton size="row" :disabled="future.length === 0" data-ui="flow.redo" @click="redo">{{ FLOW_COPY.redo }}</GcButton>
          </div>
          <div class="flows-actions">
            <GcButton :disabled="pending" data-ui="flow.save-draft" @click="saveDraft">{{ FLOW_COPY.saveDraft }}</GcButton>
            <GcButton variant="primary" :disabled="!canSaveVersion" :title="validationError ?? undefined" data-ui="flow.save-version" @click="saveVersion">{{ FLOW_COPY.saveVersion }}</GcButton>
          </div>
        </div>
        <p v-if="validationError" class="flows-validation" role="status">{{ FLOW_COPY.validation }}: {{ validationError }}</p>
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
          <textarea v-model="yamlText" :aria-label="FLOW_COPY.yaml" data-ui="flow.yaml-editor" />
          <p v-if="yamlError" role="alert" class="flows-error">{{ yamlError }}</p>
          <GcButton variant="primary" data-ui="flow.yaml-apply" @click="applyYaml">{{ FLOW_COPY.applyYaml }}</GcButton>
        </div>
      </div>
    </template>
  </GcIsland>
</template>

<style scoped>
.flows-view { display: flex; flex-direction: column; height: 100%; min-height: 0; overflow: hidden; }
.agents-flow-list { flex: none; max-height: var(--gc-size-120); overflow: auto; padding: var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-run { flex: 0 1 auto; min-height: 0; max-height: var(--gc-size-180); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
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
.flows-overview-canvas { display: flex; height: var(--gc-size-300); margin-top: var(--gc-size-16); border: var(--gc-size-1) solid var(--gc-bd); }
.flows-editor { display: flex; flex: 1; flex-direction: column; min-height: 0; }
.flows-editor-bar, .flows-simulation-bar, .flows-stepper { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-8) var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-simulation-bar p { color: var(--gc-tx2); font-size: var(--gc-size-12); }
.flows-simulation-bar label { display: flex; align-items: center; gap: var(--gc-size-4); font-size: var(--gc-size-12); }
.flows-simulation-bar select { padding: var(--gc-size-4); border: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); }
.flows-visual { display: flex; flex: 1; min-height: 0; }
.flows-inspector { width: var(--gc-size-280); overflow: auto; padding: var(--gc-size-16); border-left: var(--gc-size-1) solid var(--gc-bd); }
.flows-inspector h3 { margin-bottom: var(--gc-size-12); font-weight: 650; }
.flows-inspector label, .flows-limits label { display: grid; gap: var(--gc-size-4); margin: var(--gc-size-12) 0; color: var(--gc-tx2); font-size: var(--gc-size-12); }
.flows-inspector input, .flows-inspector select, .flows-yaml textarea, .flows-dialog input, .flows-dialog textarea { width: 100%; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-panel); color: var(--gc-tx); }
.flows-limits { margin-top: var(--gc-size-24); border-top: var(--gc-size-1) solid var(--gc-bd); }
.flows-yaml { display: flex; flex: 1; flex-direction: column; gap: var(--gc-size-8); min-height: 0; padding: var(--gc-size-12); }
.flows-yaml textarea { flex: 1; min-height: 0; resize: none; font-family: monospace; }
.flows-yaml button { align-self: flex-end; }
.flows-error, .flows-validation { padding: var(--gc-size-8) var(--gc-size-12); color: var(--gc-red); background: var(--gc-panel); }
.flows-version { flex-wrap: wrap; }
.flows-version pre { flex-basis: 100%; overflow: auto; white-space: pre-wrap; }
.flows-dialog { display: flex; align-items: end; gap: var(--gc-size-8); padding: var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flows-dialog label { flex: 1; }
.flows-dialog textarea { min-height: var(--gc-size-120); }
</style>
