import { layoutFlow } from '@/composables/flowLayout'
import { FLOW_CHECKPOINT_STATES, FLOW_COPY, FLOW_NODE_TYPES, FLOW_RESUMED_OUTCOME } from '@/constants/flows'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import type { FlowExecution } from '@/types/generated/bindings'
import type { NodeCanvasGraph, NodeCanvasState } from '@/types/nodeCanvas'

const NODE_STATES: Record<FlowExecution['nodes'][number]['state'], NodeCanvasState> = {
  queued: 'queued', running: 'running', waiting: 'waiting', completed: 'done',
  failed: 'failed', needs_attention: 'attention',
}

function nodeDuration(execution: FlowExecution, nodeId: string, run: FlowExecution['nodes'][number] | undefined, now: number): string | null {
  if (run === undefined) return null
  let started: number | null = null
  let total = 0
  let observedStart = false
  for (const event of execution.events) {
    if (event.nodeId !== nodeId) continue
    if (event.state === 'running' && (event.outcome === null || event.outcome === FLOW_RESUMED_OUTCOME)) {
      started = event.atMs
      observedStart = true
    } else if (started !== null && (event.state === 'waiting' || event.state === 'completed'
      || event.state === 'failed' || event.state === 'needs_attention')) {
      total += Math.max(0, event.atMs - started)
      started = null
    }
  }
  if (started !== null) total += Math.max(0, (run.state === 'running' ? now : execution.updatedAtMs) - started)
  if (observedStart) return FLOW_COPY.durationSeconds(Math.floor(total / MILLISECONDS_PER_SECOND))
  if (run.startedAtMs === null) return null
  const end = run.state === 'running' ? now : run.finishedAtMs ?? execution.updatedAtMs
  return FLOW_COPY.durationSeconds(Math.floor(Math.max(0, end - run.startedAtMs) / MILLISECONDS_PER_SECOND))
}

export function flowExecutionGraph(execution: FlowExecution, now = Date.now()): NodeCanvasGraph {
  const definition = execution.definition
  const nodeRuns = new Map(execution.nodes.map(node => [node.nodeId, node]))
  const eventsByEdge = new Map<string, number>()
  for (const event of execution.events) {
    if (event.state !== 'completed' || event.outcome === null) continue
    const key = `${event.nodeId}:${event.outcome}`
    eventsByEdge.set(key, (eventsByEdge.get(key) ?? 0) + 1)
  }
  const nodes = definition.nodes.map(node => {
    const type = FLOW_NODE_TYPES.find(item => item.type === node.type)
    const run = nodeRuns.get(node.id)
    const state = run?.state ?? 'queued'
    const checkpoint = execution.currentNodeId === node.id && state === 'waiting'
      && FLOW_CHECKPOINT_STATES.has(execution.state)
    return {
      id: node.id, label: node.label, subtitle: node.type, icon: type?.icon ?? '',
      x: node.position.x, y: node.position.y, state: NODE_STATES[state],
      input: type?.input ?? true,
      outputs: (type?.outcomes ?? []).map(outcome => ({ id: outcome, label: FLOW_COPY.outcomeNames[outcome] ?? FLOW_COPY.outcomeLabel })),
      problems: [],
      run: {
        status: FLOW_COPY.nodeStates[state],
        attempts: run && run.attempts > 1 ? FLOW_COPY.attemptCount(run.attempts,
          Math.max(run.attempts, node.settings?.max_attempts ?? run.attempts)) : null,
        duration: nodeDuration(execution, node.id, run, now),
        checkpoint,
        checkpointRevision: checkpoint ? execution.revision : null,
      },
    }
  })
  const edges = definition.edges.map(edge => {
    const count = eventsByEdge.get(`${edge.from}:${edge.outcome}`) ?? 0
    const label = FLOW_COPY.outcomeNames[edge.outcome] ?? FLOW_COPY.outcomeLabel
    return {
      id: `${edge.from}:${edge.outcome}`, from: edge.from, port: edge.outcome, to: edge.to,
      label: count > 0 ? `${label} · ${FLOW_COPY.edgeTakenCount(count)}` : label,
      taken: count > 0, takenCount: count,
    }
  })
  const graph = { nodes, edges }
  const layout = layoutFlow(graph)
  return { nodes: nodes.map(node => {
    const position = layout.positions.get(node.id)
    return position === undefined ? node : { ...node, ...position }
  }), edges }
}
