import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, nextTick, onBeforeUnmount, toRaw, watch, type Ref } from 'vue';
import { FlowApiError, exportFlowYaml, getFlow, parseFlowYaml, renderFlowYaml, simulateFlow, validateFlow } from '@/api/flows';
import { layoutFlow } from '@/composables/flowLayout';
import { FLOW_CANVAS, FLOW_COPY, FLOW_DEFAULT_CONCURRENCY, FLOW_DEFAULT_ROLE, FLOW_DEFAULT_RETRIES, FLOW_MAX_POSITION, FLOW_MAX_RETRIES, FLOW_NODE_TYPES, FLOW_PROVIDERS, FLOW_VALIDATION_COPY, FLOW_WORKSPACE, FLOW_YAML_VALIDATION_DELAY_MS, FLOW_WORKSPACE_FAILURE_IDENTITY } from '@/constants/flows';
import type { FlowWorkspaceFailureIdentity } from '@/constants/flows';
import type { FlowDefinition, FlowExecution, FlowNodeType, FlowRecord, FlowSimulation } from '@/types/generated/bindings';
import type { NodeCanvasGraph, NodeCanvasNode } from '@/types/nodeCanvas';
import { useFlowWorkspaceOperationsStore } from '@/stores/flowWorkspaceOperations';


type FlowNode = FlowDefinition['nodes'][number]
type FlowEdge = FlowDefinition['edges'][number]
type FlowTab = 'overview' | 'designer' | 'runs' | 'simulations' | 'versions'

interface FlowDesignerContext {
  repositoryPath: () => string | null
  draft: Ref<FlowDefinition | null>
  editor: Ref<'visual' | 'yaml'>
  selectedNodeId: Ref<string | null>
  labelInput: Ref<InstanceType<typeof GcTextInput> | null>
  yamlText: Ref<string>
  yamlError: Ref<string | null>
  yamlErrorLine: Ref<number | null>
  validationError: Ref<string | null>
  validating: Ref<boolean>
  pending: Ref<boolean>
  versionYaml: Ref<Record<number, string>>
  choices: Ref<Record<string, string>>
  simulation: Ref<FlowSimulation | null>
  simulationStep: Ref<number>
  clipboard: Ref<FlowNode[]>
  past: Ref<FlowDefinition[]>
  future: Ref<FlowDefinition[]>
  dirty: Ref<boolean>
  tab: Ref<FlowTab>
  record: Ref<FlowRecord | null>
  operationError: Ref<string | null>
  availableExecutions: () => FlowExecution[]
  selectedExecution: () => FlowExecution | null
  persistDraft: () => Promise<FlowRecord | null>
}

export function useFlowDesigner(context: FlowDesignerContext) {
const { draft, editor, selectedNodeId, labelInput, yamlText, yamlError, yamlErrorLine, validationError,
  validating, pending, versionYaml, choices, simulation, simulationStep, clipboard, past, future,
  dirty, tab, record, operationError, persistDraft } = context
const availableExecutions = computed(context.availableExecutions)
const selectedExecution = computed(context.selectedExecution)
let disposed = false
function runDesignerOperation<T>(identity: FlowWorkspaceFailureIdentity, current: () => boolean,
  operation: () => Promise<T>): Promise<T> {
  const repository = context.repositoryPath()
  return useFlowWorkspaceOperationsStore().run(repository, identity,
    () => !disposed && current() && context.repositoryPath() === repository, operation)
}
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

let yamlGeneration = 0
let validationGeneration = 0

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
  const definition = draft.value
  if (next === 'yaml' && definition !== null) {
    try {
      yamlText.value = await runDesignerOperation(FLOW_WORKSPACE_FAILURE_IDENTITY.yaml,
        () => draft.value === definition, () => renderFlowYaml(definition))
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
    const repository = context.repositoryPath()
    const parsed = await useFlowWorkspaceOperationsStore().parseYamlForFlow(repository, yamlText.value,
      current.id, () => draft.value === current && context.repositoryPath() === repository)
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
  const current = record.value
  if (current === null) return
  try {
    versionYaml.value = { ...versionYaml.value, [number]: await runDesignerOperation(FLOW_WORKSPACE_FAILURE_IDENTITY.operation,
      () => record.value === current, () => exportFlowYaml(current.summary.id, number)) }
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
  const definition = draft.value
  if (definition === null || !canSaveVersion.value || pending.value) return
  pending.value = true
  operationError.value = null
  try {
    await runDesignerOperation(FLOW_WORKSPACE_FAILURE_IDENTITY.operation, () => draft.value !== null, async () => {
    await validateFlow(definition)
    const saved = await persistDraft()
    if (saved === null) return
    simulation.value = await simulateFlow(saved.summary.id, choices.value)
    simulationStep.value = 0
    record.value = await getFlow(saved.summary.id)
    })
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
  void runDesignerOperation(FLOW_WORKSPACE_FAILURE_IDENTITY.validation,
    () => generation === validationGeneration, () => validateFlow(value)).then(() => {
    if (generation === validationGeneration) validationError.value = null
  }).catch(error => {
    if (generation === validationGeneration) validationError.value = errorText(error)
  }).finally(() => {
    if (generation === validationGeneration) validating.value = false
  })
  if (editor.value === 'visual') {
    const renderGeneration = ++yamlGeneration
    void runDesignerOperation(FLOW_WORKSPACE_FAILURE_IDENTITY.yaml,
      () => renderGeneration === yamlGeneration, () => renderFlowYaml(value)).then(yaml => {
      if (renderGeneration === yamlGeneration) yamlText.value = yaml
    }).catch(error => {
      if (renderGeneration === yamlGeneration) yamlError.value = errorText(error)
    })
  }
}, { deep: false })

onBeforeUnmount(() => {
  disposed = true
  yamlValidationGeneration += 1
  validationGeneration += 1
  yamlGeneration += 1
  if (yamlValidationTimer !== null) clearTimeout(yamlValidationTimer)
})
return {
  selectedNode, nodeType, branchingNodes, canSaveVersion, simulationEvents, currentEvent,
  canvasGraph, errorText, clone, edgeId, edit, undo, redo, connect, deleteEdge, deleteNodes, moveNodes,
  insertNode, copyNodes, pasteNodes, duplicateNodes, autoLayout, setNodeLabel, focusInspector,
  setNodeSetting, switchEditor, applyYaml, showVersionYaml, copyVersion, runSimulation,
}
}
