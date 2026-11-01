import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import GcAgentMap from '@/components/organisms/GcAgentMap.vue'
import { AGENT_MAP_COPY, AGENT_MAP_LAYOUT, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY } from '@/constants/agentRuns'
import { agentRun } from '@/tests/support/agentRunFixtures'
import { useMessagesStore } from '@/stores/messages'
import type { AgentRunDetail, AgentWorktreeOwnership } from '@/types/generated/bindings'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

enableAutoUnmount(afterEach)
beforeEach(() => setActivePinia(createPinia()))

const baseProps = {
  phase: 'ready' as const,
  runs: [],
  owners: [],
  flows: [],
  selectedRunId: null,
  selectedRun: null,
  selectedRunUnavailable: false,
  historyPhase: 'ready' as const,
  detail: null,
  recordedLog: { phase: 'ready' as const, text: '' },
  partialHistory: false,
  loadingMore: false,
}

describe('GcAgentMap', () => {
  it('shows an orchestrator and both actions for zero runs', async () => {
    const wrapper = mount(GcAgentMap, { props: baseProps })
    expect(wrapper.findAll('.agents-map-node').length).toBeGreaterThan(0)
    expect(wrapper.get('.agents-map-node.root').text()).toContain(AGENT_MAP_COPY.orchestrator)
    expect(wrapper.get('[data-ui="agent-workspace.map.empty"]').text()).toContain(AGENT_MAP_COPY.emptyTitle)
    expect(wrapper.get('[data-ui="agent-workspace.map.empty"]').classes()).toContain('gc-empty-state--stage')
    expect(wrapper.find('.agents-map-node.worktree').exists()).toBe(false)
    await wrapper.get('[data-ui="agent-workspace.map.empty"] button').trigger('click')
    expect(wrapper.emitted('newTask')).toHaveLength(1)
    await wrapper.findAll('[data-ui="agent-workspace.map.empty"] button')[1]?.trigger('click')
    expect(wrapper.emitted('startFlow')).toHaveLength(1)
  })

  it.each([1, 4])('keeps the orchestrator card in its grid cell beside %i worktrees', count => {
    const source = readFileSync(resolve(process.cwd(), 'src/components/organisms/GcAgentMap.vue'), 'utf8')
    const styleSource = source.match(/<style scoped>([\s\S]*?)<\/style>/)
    expect(styleSource).not.toBeNull()
    const style = document.createElement('style')
    style.textContent = styleSource![1]!
    document.head.append(style)
    try {
      const owners = Array.from({ length: count }, (_, index) => ({
        worktree: { path: `/work/${index}`, branchName: `branch-${index}` }, owner: null,
      })) as unknown as AgentWorktreeOwnership[]
      const wrapper = mount(GcAgentMap, { props: { ...baseProps, owners } })
      expect(wrapper.findAll('.agents-map-node.worktree')).toHaveLength(count)
      expect(wrapper.findAll('.agents-map-list > ul > li')).toHaveLength(2)
      expect(wrapper.get('.agents-map-worktrees').classes()).toContain('agents-map-worktrees-direct')
      const root = wrapper.get('.agents-map-node.root').element
      expect(getComputedStyle(root).position).toBe('relative')
    } finally {
      style.remove()
    }
  })

  it('updates the run node from lifecycle props and fills the inspector on selection', async () => {
    const run = agentRun({ worktreePath: '/work/agent-one', worktreeId: 'one', state: 'running' })
    const wrapper = mount(GcAgentMap, { props: { ...baseProps, runs: [run] } })
    expect(wrapper.findAll('.agents-map-node').length).toBeGreaterThan(0)
    expect(wrapper.get('.agents-map-node.run').attributes('data-state')).toBe('running')
    expect(wrapper.get('[data-ui="agent-workspace.map.nodes"]').text()).not.toContain('/work/agent-one')
    await wrapper.get('.agents-map-node.run').trigger('click')
    expect(wrapper.emitted('selectRun')?.[0]).toEqual([run.runId])
    await wrapper.setProps({ selectedRunId: run.runId, selectedRun: run,
      detail: { run, repositoryConflictRunId: null, userLayer: null, worktreeAvailability: 'missing', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null,
        egressDenials: [], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0 } })
    expect(wrapper.get('.agents-map-inspector').text()).toContain(run.runId.slice(0, AGENT_MAP_LAYOUT.shortId))
    expect(wrapper.get('.agents-map-inspector').text()).not.toContain(AGENT_WORKBENCH_COPY.unknown)
    expect(wrapper.get('.agents-map-inspector').text()).not.toContain(AGENT_MAP_COPY.unavailableWorktree)
    await wrapper.get('.agents-map-inspector button').trigger('click')
    expect(wrapper.emitted('openWorkbench')).toHaveLength(1)
    await wrapper.setProps({ runs: [agentRun({ ...run, state: 'failed', revision: run.revision + 1 })] })
    expect(wrapper.get('.agents-map-node.run').attributes('data-state')).toBe('failed')
  })

  it('shows the blocking run for a queued repository conflict', () => {
    const conflictId = '00000000000000000000000000000002'
    const run = agentRun({ state: 'queued' })
    const detail: AgentRunDetail = { run, repositoryConflictRunId: conflictId, userLayer: null,
      worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null,
      nextArtifactId: null, egressDenials: [], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0 }
    const wrapper = mount(GcAgentMap, { props: { ...baseProps, runs: [run], selectedRunId: run.runId,
      selectedRun: run, detail } })
    expect(wrapper.get('[data-ui="agent-workspace.map.repository-conflict"]').text())
      .toContain(`${AGENT_MAP_COPY.repositoryConflict}: ${conflictId}`)
  })

  it('waits for selected run history before reporting its step or worktree availability', async () => {
    const run = agentRun({ worktreePath: '/work/agent-one', worktreeId: 'one' })
    const wrapper = mount(GcAgentMap, { props: { ...baseProps, runs: [run], selectedRunId: run.runId,
      selectedRun: run, historyPhase: 'loading' } })
    const inspector = wrapper.get('[data-ui="agent-workspace.map.inspector"]')
    expect(inspector.text()).toContain(run.runId.slice(0, AGENT_MAP_LAYOUT.shortId))
    expect(inspector.find('[data-ui="agent-workspace.map.current-step"]').exists()).toBe(false)
    expect(inspector.find('[data-ui="agent-workspace.map.latest-event"]').exists()).toBe(false)
    expect(inspector.text()).not.toContain(AGENT_MAP_COPY.unavailableWorktree)

    const step: AgentRunDetail['steps'][number] = { runId: run.runId, sequence: 1, eventSequence: 1,
      attempt: 1, revision: 1, runState: 'running', kind: 'admission', state: 'succeeded',
      startedAtMs: 100, finishedAtMs: 150, failure: null }
    const detail: AgentRunDetail = { run, repositoryConflictRunId: null, userLayer: null, worktreeAvailability: 'missing', steps: [step], artifacts: [],
      nextStepSequence: null, nextArtifactId: null, egressDenials: [], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0 }
    await wrapper.setProps({ historyPhase: 'ready', detail })
    expect(inspector.get('[data-ui="agent-workspace.map.current-step"]').text()).toContain('admission')
    expect(inspector.text()).not.toContain(AGENT_MAP_COPY.unavailableWorktree)

    await wrapper.setProps({ historyPhase: 'loading' })
    expect(inspector.find('[data-ui="agent-workspace.map.current-step"]').exists()).toBe(false)
    expect(inspector.text()).not.toContain(AGENT_MAP_COPY.unavailableWorktree)

    const other = agentRun({ runId: '00000000000000000000000000000002', worktreePath: '/work/agent-two' })
    await wrapper.setProps({ runs: [run, other], selectedRunId: other.runId, selectedRun: other,
      historyPhase: 'ready' })
    expect(inspector.find('[data-ui="agent-workspace.map.current-step"]').exists()).toBe(false)
    expect(inspector.text()).not.toContain(AGENT_WORKSPACE_COPY.unavailable)
    expect(inspector.text()).not.toContain(AGENT_MAP_COPY.unavailableWorktree)
  })

  it('labels a paginated step as loaded history until the final step page arrives', async () => {
    const run = agentRun()
    const firstStep: AgentRunDetail['steps'][number] = { runId: run.runId, sequence: 1, eventSequence: 1, attempt: 1, revision: 1,
      runState: 'running', kind: 'admission', state: 'succeeded', startedAtMs: 100, finishedAtMs: 150, failure: null }
    const laterStep: AgentRunDetail['steps'][number] = { ...firstStep, sequence: 2, eventSequence: 2, kind: 'execution' }
    const detail: AgentRunDetail = { run, repositoryConflictRunId: null, userLayer: null, worktreeAvailability: 'none', steps: [firstStep], artifacts: [],
      nextStepSequence: firstStep.sequence, nextArtifactId: null, egressDenials: [], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0 }
    const wrapper = mount(GcAgentMap, { props: { ...baseProps, runs: [run], selectedRunId: run.runId,
      selectedRun: run, detail, partialHistory: true } })
    const inspector = wrapper.get('[data-ui="agent-workspace.map.inspector"]')
    expect(inspector.get('[data-ui="agent-workspace.map.current-step"]').text())
      .toContain(AGENT_WORKBENCH_COPY.currentStepLoaded)
    expect(inspector.get('[data-ui="agent-workspace.map.current-step"]').text()).toContain('admission')
    expect(inspector.text()).toContain(AGENT_MAP_COPY.latestLoadedEvent)
    expect(inspector.get('[data-ui="agent-workspace.map.latest-event"]').text()).toBe('admission · succeeded')

    await wrapper.setProps({ detail: { ...detail, steps: [] } })
    expect(inspector.get('[data-ui="agent-workspace.map.latest-event"]').text())
      .toBe(AGENT_WORKBENCH_COPY.noUpdateLoaded)

    await wrapper.setProps({ detail: { ...detail, steps: [...detail.steps, laterStep],
      nextStepSequence: null, nextArtifactId: 'remaining-artifact' } })
    expect(inspector.get('[data-ui="agent-workspace.map.current-step"]').text())
      .toContain(AGENT_MAP_COPY.currentStep)
    expect(inspector.get('[data-ui="agent-workspace.map.current-step"]').text()).toContain('execution')
    expect(inspector.text()).toContain(AGENT_MAP_COPY.latestEvent)
    expect(inspector.text()).not.toContain(AGENT_MAP_COPY.latestLoadedEvent)
    expect(inspector.get('[data-ui="agent-workspace.map.latest-event"]').text()).toBe('execution · succeeded')
  })

  it('shows an empty map Output when only step history is paginated', () => {
    const run = agentRun()
    const detail: AgentRunDetail = { run, repositoryConflictRunId: null, userLayer: null,
      worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: 1, nextArtifactId: null,
      egressDenials: [], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0 }
    const wrapper = mount(GcAgentMap, { props: { ...baseProps, runs: [run], selectedRunId: run.runId,
      selectedRun: run, detail, partialHistory: true, recordedLog: { phase: 'empty' as const, text: '' } } })
    expect(wrapper.get('[data-ui="agent-workspace.map.console.empty"]').text()).toContain(AGENT_WORKBENCH_COPY.noRecordedLog)
    expect(wrapper.find('[data-ui="agent-workspace.map.log-partial"]').exists()).toBe(false)
  })

  it('switches console tabs and filters recorded lines beneath the map', async () => {
    const run = agentRun()
    const wrapper = mount(GcAgentMap, { props: { ...baseProps, runs: [run], selectedRunId: run.runId,
      selectedRun: run, recordedLog: { phase: 'ready' as const, text: 'alpha\nbeta' } } })
    expect(wrapper.findAll('[data-ui^="agent-workspace.map.console."]').length).toBeGreaterThan(0)
    await wrapper.get('[data-ui="agent-workspace.map.console.raw"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.map.console.raw"]').attributes('aria-selected')).toBe('true')
    await wrapper.get('[data-ui="agent-workspace.map.log-filter"]').setValue('beta')
    expect(wrapper.get('[data-ui="agent-workspace.map.console.lines"]').text()).toBe('beta')
    await wrapper.get('[data-ui="agent-workspace.map.console.commands"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.map.console.lines"]').text()).toBe('')
    expect(useMessagesStore().items.some(item => item.text === AGENT_WORKBENCH_COPY.commandsUnavailable)).toBe(true)
  })

  it('passes the graph through its single canvas slot', () => {
    const run = agentRun()
    const wrapper = mount(GcAgentMap, { props: { ...baseProps, runs: [run] },
      slots: { canvas: ({ graph }: { graph: NodeCanvasGraph }) => graph.nodes.map(node => node.id).join(',') } })
    expect(wrapper.get('[data-ui="agent-workspace.map.nodes"]').text()).toContain(`run:${run.runId}`)
    expect(wrapper.find('.agents-map-list').exists()).toBe(false)
  })

  it('renders typed unavailability when the repository disappears', () => {
    const wrapper = mount(GcAgentMap, { props: { ...baseProps, phase: 'repositoryUnavailable' } })
    expect(wrapper.text()).toContain(AGENT_WORKBENCH_COPY.mapTitle)
    expect(wrapper.find('[data-ui="agent-workspace.map.nodes"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="agent-workspace.map.empty"]').exists()).toBe(false)
  })
})
