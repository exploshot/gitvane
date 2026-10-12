import { AGENT_MAP_COPY, AGENT_MAP_LAYOUT, AGENT_WORKBENCH_COPY } from '@/constants/agentRuns'
import type { AgentRun, AgentWorktreeOwnership } from '@/types/generated/bindings'
import type { NodeCanvasGraph, NodeCanvasState } from '@/types/nodeCanvas'

export interface AgentMapFlowExecution {
  readonly id: string
  readonly label: string
  readonly state: NodeCanvasState
  readonly runIds: readonly AgentRun['runId'][]
  readonly targetBranch?: string
}

function canvasState(state: AgentRun['state']): NodeCanvasState {
  switch (state) {
    case 'preparing':
    case 'running':
    case 'pausing': return 'running'
    case 'queued': return 'queued'
    case 'waitingForAccount':
    case 'paused': return 'waiting'
    case 'completed': return 'done'
    case 'failed':
    case 'cancelled': return 'failed'
    case 'recoveryBlocked':
    case 'cancelling': return 'attention'
    case 'idle': return 'idle'
  }
}

function groupOrder(state: NodeCanvasState): number {
  if (state === 'running') return AGENT_MAP_LAYOUT.runningOrder
  if (state === 'waiting' || state === 'attention' || state === 'failed' || state === 'done') return AGENT_MAP_LAYOUT.reviewOrder
  return AGENT_MAP_LAYOUT.queuedOrder
}

export function deriveAgentMap(
  runs: readonly AgentRun[],
  flows: readonly AgentMapFlowExecution[] = [],
  owners: readonly AgentWorktreeOwnership[] = [],
): NodeCanvasGraph {
  const nodes: NodeCanvasGraph['nodes'][number][] = [{
    id: AGENT_MAP_LAYOUT.rootId,
    label: AGENT_MAP_COPY.orchestrator,
    subtitle: AGENT_MAP_COPY.orchestratorSubtitle,
    icon: AGENT_MAP_COPY.orchestratorIcon,
    x: AGENT_MAP_LAYOUT.rootX,
    y: AGENT_MAP_LAYOUT.rootY,
    state: 'idle',
    input: false,
    outputs: [{ id: AGENT_MAP_LAYOUT.outputPort, label: AGENT_MAP_COPY.output }],
    problems: [],
  }]
  const edges: NodeCanvasGraph['edges'][number][] = []
  const grouped = [...runs].sort((left, right) =>
    groupOrder(canvasState(left.state)) - groupOrder(canvasState(right.state))
    || left.createdAtMs - right.createdAtMs || left.runId.localeCompare(right.runId))
  const flowByRun = new Map(flows.flatMap(flow => flow.runIds.map(runId => [runId, flow] as const)))
  const activeFlows = flows.filter(flow => grouped.some(run => flow.runIds.includes(run.runId)))
  for (const [index, flow] of activeFlows.entries()) {
    const id = `${AGENT_MAP_LAYOUT.flowPrefix}${flow.id}`
    nodes.push({ id, label: flow.label, subtitle: AGENT_MAP_COPY.flowExecution, icon: AGENT_MAP_COPY.flowIcon,
      x: AGENT_MAP_LAYOUT.flowX, y: AGENT_MAP_LAYOUT.rootY + index * AGENT_MAP_LAYOUT.rowGap,
      state: flow.state, input: true,
      outputs: [{ id: AGENT_MAP_LAYOUT.outputPort, label: AGENT_MAP_COPY.output }], problems: [] })
    edges.push({ id: `${AGENT_MAP_LAYOUT.rootId}:${id}`, from: AGENT_MAP_LAYOUT.rootId,
      port: AGENT_MAP_LAYOUT.outputPort, to: id, label: AGENT_MAP_COPY.flowExecution, taken: true })
  }
  for (const [index, run] of grouped.entries()) {
    const id = `${AGENT_MAP_LAYOUT.runPrefix}${run.runId}`
    const flow = flowByRun.get(run.runId)
    const from = flow === undefined ? AGENT_MAP_LAYOUT.rootId : `${AGENT_MAP_LAYOUT.flowPrefix}${flow.id}`
    nodes.push({ id, label: run.displayName ?? AGENT_WORKBENCH_COPY.runTitle(
      AGENT_WORKBENCH_COPY.runKinds[run.kind], run.runId.slice(0, AGENT_MAP_LAYOUT.shortId)),
      subtitle: [run.provider, run.ticketRef, run.state === 'failed' || run.state === 'recoveryBlocked' ? null : run.state]
        .filter((value): value is string => value !== null).join(' · '),
      icon: AGENT_MAP_COPY.runIcon,
      x: flow === undefined ? AGENT_MAP_LAYOUT.runX : AGENT_MAP_LAYOUT.groupedRunX,
      y: AGENT_MAP_LAYOUT.rootY + index * AGENT_MAP_LAYOUT.rowGap,
      state: canvasState(run.state), input: true, outputs: [], problems: [] })
    edges.push({ id: `${from}:${id}`, from, port: AGENT_MAP_LAYOUT.outputPort,
      to: id, label: run.ticketRef ?? AGENT_MAP_COPY.ticketUnavailable, taken: true })
  }
  for (const [index, ownership] of owners.entries()) {
    const id = `${AGENT_MAP_LAYOUT.worktreePrefix}${ownership.worktree.path}`
    const runId = ownership.owner?.runId
    const runNode = runId === undefined ? undefined : nodes.find(node => node.id === `${AGENT_MAP_LAYOUT.runPrefix}${runId}`)
    const from = runNode?.id ?? AGENT_MAP_LAYOUT.rootId
    nodes.push({ id, label: ownership.worktree.branchName ?? AGENT_MAP_COPY.worktree,
      subtitle: AGENT_MAP_COPY.worktree, icon: AGENT_MAP_COPY.runIcon,
      x: AGENT_MAP_LAYOUT.groupedRunX + AGENT_MAP_LAYOUT.flowX,
      y: AGENT_MAP_LAYOUT.rootY + index * AGENT_MAP_LAYOUT.rowGap,
      state: 'idle', input: true, outputs: [], problems: [] })
    edges.push({ id: `${from}:${id}`, from, port: AGENT_MAP_LAYOUT.outputPort,
      to: id, label: AGENT_MAP_COPY.worktree, taken: true })
  }
  return { nodes, edges }
}
