import { describe, expect, it } from 'vitest'
import { deriveAgentMap } from '@/composables/useAgentMap'
import { AGENT_MAP_COPY, AGENT_MAP_LAYOUT } from '@/constants/agentRuns'
import { FLOW_CANVAS } from '@/constants/flows'
import { flowNodeHeight, routeFlow } from '@/composables/flowLayout'
import { agentRun } from '@/tests/support/agentRunFixtures'
import type { AgentWorktreeOwnership } from '@/types/generated/bindings'

describe('deriveAgentMap', () => {
  it('keeps a single orchestrator node and no edges for zero runs', () => {
    const graph = deriveAgentMap([])
    expect(graph.nodes.length).toBeGreaterThan(0)
    expect(graph.nodes).toHaveLength(1)
    expect(graph.nodes[0]?.label).toBe(AGENT_MAP_COPY.orchestrator)
    expect(graph.edges).toHaveLength(0)
  })

  it('links one run directly to the orchestrator without a worktree node', () => {
    const run = agentRun({ worktreePath: '/work/agent', worktreeId: 'agent' })
    const graph = deriveAgentMap([run])
    expect(graph.nodes.length).toBeGreaterThan(0)
    expect(graph.edges.length).toBeGreaterThan(0)
    expect(graph.nodes).toHaveLength(2)
    expect(graph.edges).toHaveLength(1)
    expect(graph.edges[0]).toMatchObject({ from: AGENT_MAP_LAYOUT.rootId,
      to: `${AGENT_MAP_LAYOUT.runPrefix}${run.runId}`, label: AGENT_MAP_COPY.ticketUnavailable })
    expect(graph.nodes.some(node => node.label.includes('/work/agent'))).toBe(false)
    expect(graph.nodes[1]?.subtitle).toContain(run.state)
  })

  it('links owned worktrees to their run and unowned worktrees to the orchestrator', () => {
    const run = agentRun()
    const owners = [
      { worktree: { path: '/work/owned', branchName: 'feature' }, owner: { runId: run.runId } },
      { worktree: { path: '/work/free', branchName: 'free' }, owner: null },
    ] as unknown as AgentWorktreeOwnership[]
    const graph = deriveAgentMap([run], [], owners)
    expect(graph.nodes.filter(node => node.id.startsWith(AGENT_MAP_LAYOUT.worktreePrefix))).toHaveLength(2)
    expect(graph.edges).toContainEqual(expect.objectContaining({
      from: `${AGENT_MAP_LAYOUT.runPrefix}${run.runId}`,
      to: `${AGENT_MAP_LAYOUT.worktreePrefix}/work/owned`,
    }))
    expect(graph.edges).toContainEqual(expect.objectContaining({
      from: AGENT_MAP_LAYOUT.rootId,
      to: `${AGENT_MAP_LAYOUT.worktreePrefix}/work/free`,
    }))
  })

  it.each([1, 4])('keeps %i worktree rects outside the orchestrator and connects their edges', count => {
    const owners = Array.from({ length: count }, (_, index) => ({
      worktree: { path: `/work/${index}`, branchName: `branch-${index}` }, owner: null,
    })) as unknown as AgentWorktreeOwnership[]
    const graph = deriveAgentMap([], [], owners)
    const root = graph.nodes.find(node => node.id === AGENT_MAP_LAYOUT.rootId)
    const worktrees = graph.nodes.filter(node => node.id.startsWith(AGENT_MAP_LAYOUT.worktreePrefix))
    expect(root).toBeDefined()
    expect(worktrees).toHaveLength(count)
    expect(graph.edges).toHaveLength(count)
    const rootRect = { left: root!.x, top: root!.y,
      right: root!.x + FLOW_CANVAS.nodeWidth, bottom: root!.y + flowNodeHeight(root!) }
    const routes = routeFlow(graph).routes
    expect(routes).toHaveLength(count)
    for (const node of worktrees) {
      const rect = { left: node.x, top: node.y,
        right: node.x + FLOW_CANVAS.nodeWidth, bottom: node.y + flowNodeHeight(node) }
      const intersects = rect.left < rootRect.right && rect.right > rootRect.left
        && rect.top < rootRect.bottom && rect.bottom > rootRect.top
      expect(intersects).toBe(false)
      const edge = graph.edges.find(candidate => candidate.to === node.id)
      expect(edge?.from).toBe(root!.id)
      const route = routes.find(candidate => candidate.id === edge?.id)
      expect(route?.points[0]?.x).toBe(rootRect.right)
      expect(route?.points.at(-1)?.x).toBe(rect.left)
    }
  })

  it('uses the stored run display name on the map', () => {
    const run = agentRun({ displayName: 'Review auth changes' })
    const graph = deriveAgentMap([run])
    expect(graph.nodes.length).toBeGreaterThan(0)
    expect(graph.nodes[1]?.label).toBe('Review auth changes')
  })

  it('maps stored provider and ticket to the run subtitle and edge', () => {
    const run = agentRun({ provider: 'OpenAI', ticketRef: 'NGG-1729' })
    const graph = deriveAgentMap([run])
    expect(graph.nodes).toHaveLength(2)
    expect(graph.edges).toHaveLength(1)
    expect(graph.nodes[1]?.subtitle).toContain('OpenAI')
    expect(graph.nodes[1]?.subtitle).toContain('NGG-1729')
    expect(graph.edges[0]?.label).toBe('NGG-1729')
  })

  it('orders three mixed runs as Running, Awaiting review, Queued', () => {
    const queued = agentRun({ runId: '00000000000000000000000000000001', state: 'queued' })
    const reviewing = agentRun({ runId: '00000000000000000000000000000002', state: 'completed' })
    const running = agentRun({ runId: '00000000000000000000000000000003', state: 'running' })
    const graph = deriveAgentMap([queued, reviewing, running])
    expect(graph.nodes.length).toBeGreaterThan(0)
    expect(graph.edges.length).toBeGreaterThan(0)
    expect(graph.nodes.slice(1).map(node => node.id)).toEqual([
      `${AGENT_MAP_LAYOUT.runPrefix}${running.runId}`,
      `${AGENT_MAP_LAYOUT.runPrefix}${reviewing.runId}`,
      `${AGENT_MAP_LAYOUT.runPrefix}${queued.runId}`,
    ])
    expect(graph.nodes.slice(1).map(node => node.state)).toEqual(['running', 'done', 'queued'])
    expect(graph.edges).toHaveLength(3)
    expect(graph.nodes.slice(1).map(node => node.y)).toEqual([
      AGENT_MAP_LAYOUT.rootY,
      AGENT_MAP_LAYOUT.rootY + AGENT_MAP_LAYOUT.rowGap,
      AGENT_MAP_LAYOUT.rootY + AGENT_MAP_LAYOUT.rowGap * 2,
    ])
  })

  it('places a typed flow execution between its run and the orchestrator', () => {
    const run = agentRun()
    const graph = deriveAgentMap([run], [{ id: 'flow-one', label: 'Review flow', state: 'running', runIds: [run.runId] }])
    expect(graph.nodes.length).toBeGreaterThan(0)
    expect(graph.edges.length).toBeGreaterThan(0)
    expect(graph.nodes).toHaveLength(3)
    expect(graph.edges.map(edge => `${edge.from}->${edge.to}`)).toEqual([
      'orchestrator->flow:flow-one',
      `flow:flow-one->run:${run.runId}`,
    ])
  })
})
