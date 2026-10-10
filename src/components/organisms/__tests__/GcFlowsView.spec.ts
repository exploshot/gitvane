import { flushPromises, mount } from '@vue/test-utils'
import { reactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcFlowsView from '@/components/organisms/GcFlowsView.vue'
import GcNodeCanvas from '@/components/organisms/GcNodeCanvas.vue'
import type { AgentRunDetail, FlowDefinition, FlowRecord, FlowSimulation } from '@/types/generated/bindings'
import { agentRun } from '@/tests/support/agentRunFixtures'
import { AGENT_RUN_SHORT_ID_LENGTH, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY } from '@/constants/agentRuns'

const mocks = vi.hoisted(() => ({
  listFlows: vi.fn(), getFlow: vi.fn(), createFlow: vi.fn(), duplicateFlow: vi.fn(),
  archiveFlow: vi.fn(), restoreFlow: vi.fn(), saveFlowDraft: vi.fn(),
  saveFlowVersion: vi.fn(), importFlowYaml: vi.fn(), exportFlowYaml: vi.fn(),
  validateFlow: vi.fn(), parseFlowYaml: vi.fn(), renderFlowYaml: vi.fn(),
  simulateFlow: vi.fn(),
  listRecentBusInbox: vi.fn(),
}))

vi.mock('@/api/agentBus', () => ({ listRecentBusInbox: mocks.listRecentBusInbox }))

vi.mock('@/api/flows', () => ({
  ...mocks,
  FlowApiError: class FlowApiError extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
}))

function fixture(): FlowRecord {
  const draft = {
    version: 1,
    id: 'example',
    name: 'Example flow',
    limits: { max_parallel_agents: 2, max_steps: 20 },
    nodes: [
      { id: 'start', type: 'package.received', label: 'Start', position: { x: 0, y: 0 }, settings: {} },
      { id: 'worker', type: 'agents.run', label: 'Worker', position: { x: 256, y: 0 }, settings: { role: 'Implement', provider: 'auto', concurrency: 1, workspace: 'isolated' } },
      { id: 'done', type: 'delivery.cleanup', label: 'Done', position: { x: 512, y: 0 }, settings: {} },
    ],
    edges: [
      { from: 'start', outcome: 'received', to: 'worker' },
      { from: 'worker', outcome: 'completed', to: 'done' },
      { from: 'worker', outcome: 'failed', to: 'done' },
    ],
  } as unknown as FlowDefinition
  return {
    summary: { id: draft.id, name: draft.name, archived: false, latest_version: 0 },
    draft,
    versions: [],
    simulations: [],
  }
}

async function openDesigner() {
  const wrapper = mount(GcFlowsView)
  await flushPromises()
  await wrapper.get('[data-flow="example"] button').trigger('click')
  await flushPromises()
  await wrapper.get('[data-ui="flow.tab.designer"]').trigger('click')
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listFlows.mockResolvedValue([fixture().summary])
  mocks.getFlow.mockImplementation(async () => fixture())
  mocks.validateFlow.mockResolvedValue(undefined)
  mocks.renderFlowYaml.mockResolvedValue('version: 1\nid: example')
  mocks.saveFlowDraft.mockImplementation(async (definition: FlowDefinition) => ({
    ...fixture(), draft: structuredClone(definition),
  }))
  mocks.saveFlowVersion.mockResolvedValue({ number: 1, definition: fixture().draft })
  mocks.simulateFlow.mockResolvedValue({
    definition: fixture().draft,
    choices: {},
    events: [
      { node_id: 'start', outcome: 'received', attempt: 0 },
      { node_id: 'worker', outcome: 'completed', attempt: 0 },
      { node_id: 'done', outcome: null, attempt: 0 },
    ],
  } as FlowSimulation)
  mocks.listRecentBusInbox.mockResolvedValue({ rows: [], nextSeq: 0, hasMore: false })
})
afterEach(() => { vi.unstubAllGlobals() })

describe('GcFlowsView', () => {
  it('keeps the run ledger beside flow definitions and emits run navigation', async () => {
    const first = agentRun({ runId: '00000000000000000000000000000001', createdAtMs: 200 })
    const second = agentRun({ runId: '00000000000000000000000000000002', createdAtMs: 100, kind: 'author' })
    const wrapper = mount(GcFlowsView, { props: {
      runs: [first, second], runsPhase: 'ready', runId: first.runId,
      runHistoryPhase: 'loading', showRun: true,
    } })
    await flushPromises()
    const rows = wrapper.findAll('[data-ui="flow.run-ledger"] button')
    expect(rows).toHaveLength(2)
    expect(rows[0]?.text()).toContain(first.runId)
    expect(rows[1]?.text()).toContain(second.runId)
    expect(rows[0]?.text()).toContain(AGENT_WORKBENCH_COPY.runTitle(
      AGENT_WORKBENCH_COPY.runKinds.localTask, first.runId.slice(0, AGENT_RUN_SHORT_ID_LENGTH)))
    expect(rows[1]?.text()).toContain(AGENT_WORKBENCH_COPY.runTitle(
      AGENT_WORKBENCH_COPY.runKinds.author, second.runId.slice(0, AGENT_RUN_SHORT_ID_LENGTH)))
    expect(wrapper.get('[data-ui="flow.selected-run"]').text()).toContain('Loading run history')
    expect(wrapper.find('[data-flow="example"]').exists()).toBe(true)
    await rows[1]?.trigger('click')
    expect(wrapper.emitted('selectRun')).toEqual([[second.runId]])
    await wrapper.setProps({ runId: second.runId, runHistoryPhase: 'unavailable' })
    expect(wrapper.get('[data-ui="flow.selected-run"]').text()).toContain('Run history unavailable')
    await wrapper.get('[data-ui="agent-workspace.flows.open-workbench"]').trigger('click')
    expect(wrapper.emitted('openWorkbench')).toHaveLength(1)
  })

  it('distinguishes an empty run ledger from an unavailable listing', async () => {
    const wrapper = mount(GcFlowsView, { props: { runs: [], runsPhase: 'ready' } })
    await flushPromises()
    expect(wrapper.get('[data-ui="flow.run-ledger"]').text()).toContain('No runs reported')
    await wrapper.setProps({ runsPhase: 'repositoryUnavailable' })
    expect(wrapper.get('[data-ui="flow.run-ledger"]').text()).toContain('Repository unavailable')
  })

  it('keeps repository receipt scope and typed delivery states in the run browser', async () => {
    const run = agentRun()
    const wrapper = mount(GcFlowsView, { props: {
      runs: [run], runsPhase: 'ready', runId: run.runId,
      runHistoryPhase: 'ready', showRun: true,
      workspaceReceiptsPhase: 'ready',
      workspaceReceipts: [{
        message: { sender: 'gui', id: 'message', seq: 1, threadId: 'thread', kind: 'note',
          body: 'hello', sentAtMs: 1, provenance: 'human' },
        delivery: null,
        receipts: [{ id: 'receipt', recipient: 'agent-principal', state: 'acked',
          ackedAtMs: 2, refusalReason: null }],
      }],
    } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.flows.receipts"]').text()).toContain('thread · note')
    expect(wrapper.get('[data-ui="agent-workspace.flows.receipts"]').text()).toContain('agent-principal · Delivered')
    expect(wrapper.get('[data-ui="flow.selected-run"]').text()).toContain(AGENT_WORKSPACE_COPY.workspaceReceiptsScope)
  })

  it('shows the selected recorded run path and artifacts separately from flow definitions', async () => {
    const run = agentRun()
    const detail: AgentRunDetail = {
      run, worktreeAvailability: 'removed',
      steps: [{ runId: run.runId, sequence: 1, eventSequence: 1, attempt: 1, revision: 1,
        runState: 'running', kind: 'execution', state: 'succeeded', startedAtMs: 100, finishedAtMs: 150, failure: null }],
      artifacts: [{ id: 'a'.repeat(32), runId: run.runId, stepSequence: 1, kind: 'snapshot',
        sha256Hex: 'b'.repeat(64), sizeBytes: 12, createdAtMs: 150, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null,
    }
    const wrapper = mount(GcFlowsView, { props: {
      runId: run.runId, runDetail: detail, runHistoryPhase: 'ready', showRun: true,
    } })
    await flushPromises()
    expect(wrapper.get('[data-ui="flow.selected-run"]').text()).toContain(run.runId)
    expect(wrapper.get('[data-ui="flow.selected-run"]').text()).toContain('no recorded flow link')
    expect(wrapper.get('[data-ui="flow.run-steps"]').text()).toContain('execution · succeeded')
    expect(wrapper.get('[data-ui="flow.run-artifacts"]').text()).toContain('snapshot')
    expect(wrapper.get('[data-ui="flow.run-artifacts"]').text()).toContain('12 bytes')
    await wrapper.get('[data-flow="example"] button').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="flow.tab.designer"]').trigger('click')
    expect(wrapper.find('[data-ui="flow.run-steps"]').exists()).toBe(false)
    expect(wrapper.findComponent(GcNodeCanvas).exists()).toBe(true)
    await wrapper.get('[data-ui="flow.tab.runs"]').trigger('click')
    expect(wrapper.get('[data-ui="flow.run-steps"]').text()).toContain('execution · succeeded')
  })

  it('shows agent bus delivery receipts when the run has no artifacts', async () => {
    const run = agentRun()
    mocks.listRecentBusInbox.mockResolvedValue({ rows: [{
      message: { sender: 'gui', id: 'message', seq: 1, threadId: 'thread', kind: 'note', body: 'hello', sentAtMs: 1, provenance: 'human' },
      delivery: null,
      receipts: [{ id: 'receipt', recipient: run.runId, state: 'acked', ackedAtMs: 2, refusalReason: null }],
    }], nextSeq: 1, hasMore: false })
    const wrapper = mount(GcFlowsView, { props: {
      runId: run.runId, runDetail: { run, worktreeAvailability: 'none', steps: [], artifacts: [],
        nextStepSequence: null, nextArtifactId: null },
      runHistoryPhase: 'ready', showRun: true, busPrincipalId: 'gui',
    } })
    await flushPromises()
    expect(mocks.listRecentBusInbox).toHaveBeenCalledWith('gui', expect.any(Number))
    expect(wrapper.get('[data-ui="flow.run-receipts"]').text()).toContain('Delivered')
    expect(wrapper.find('[data-ui="flow.run-artifacts"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="flow.selected-run"]').text()).toContain('No artifacts were recorded.')
  })

  it('shows unavailable run history and never reuses a different run receipt', async () => {
    const stale = agentRun()
    const selected = agentRun({ runId: '00000000000000000000000000000002' })
    const wrapper = mount(GcFlowsView, { props: {
      runId: selected.runId, runDetail: { run: stale, worktreeAvailability: 'none',
        steps: [], artifacts: [{ id: 'a'.repeat(32), runId: stale.runId, stepSequence: null,
          kind: 'stale-snapshot', sha256Hex: 'b'.repeat(64), sizeBytes: 12, createdAtMs: 1, expiresAtMs: null }],
        nextStepSequence: null, nextArtifactId: null },
      runHistoryPhase: 'ready', showRun: true,
    } })
    await flushPromises()
    expect(wrapper.find('[data-ui="flow.run-receipts"]').exists()).toBe(false)
    await wrapper.setProps({ runHistoryPhase: 'unavailable' })
    expect(wrapper.get('[data-ui="flow.selected-run"]').text()).toContain(AGENT_WORKSPACE_COPY.unavailable)
    expect(wrapper.find('[data-ui="flow.run-receipts"]').exists()).toBe(false)
  })
  it('edits the designer and saves an immutable version after the draft', async () => {
    const wrapper = await openDesigner()
    await wrapper.get('[data-node="worker"]').trigger('click')
    await wrapper.get('[data-ui="flow.node-label"]').setValue('Updated worker')
    await wrapper.get('[data-ui="flow.node-label"]').trigger('change')
    await flushPromises()
    await wrapper.get('[data-ui="flow.save-version"]').trigger('click')
    await flushPromises()
    expect(mocks.saveFlowDraft).toHaveBeenCalledOnce()
    expect(mocks.saveFlowDraft.mock.calls[0]?.[0].nodes[1].label).toBe('Updated worker')
    expect(mocks.saveFlowVersion).toHaveBeenCalledWith('example')
  })

  it('replaces and deletes a connection, then undoes and redoes the draft edit', async () => {
    const wrapper = await openDesigner()
    const canvas = wrapper.getComponent(GcNodeCanvas)
    canvas.vm.$emit('connect', 'start', 'received', 'done')
    await flushPromises()
    let edges = wrapper.getComponent(GcNodeCanvas).props('graph').edges
    expect(edges).toHaveLength(3)
    expect(edges.find(edge => edge.from === 'start')?.to).toBe('done')
    canvas.vm.$emit('deleteEdge', 'start:received')
    await flushPromises()
    edges = wrapper.getComponent(GcNodeCanvas).props('graph').edges
    expect(edges).toHaveLength(2)
    await wrapper.get('[data-ui="flow.undo"]').trigger('click')
    edges = wrapper.getComponent(GcNodeCanvas).props('graph').edges
    expect(edges).toHaveLength(3)
    await wrapper.get('[data-ui="flow.redo"]').trigger('click')
    edges = wrapper.getComponent(GcNodeCanvas).props('graph').edges
    expect(edges).toHaveLength(2)
  })

  it('inserts a node on an outcome and reconnects the previous target', async () => {
    const wrapper = await openDesigner()
    wrapper.getComponent(GcNodeCanvas).vm.$emit('insert', 'agents.plan', 96, 48, 'start', 'received')
    await flushPromises()
    const graph = wrapper.getComponent(GcNodeCanvas).props('graph')
    expect(graph.nodes).toHaveLength(4)
    const inserted = graph.nodes.find(node => node.subtitle === 'agents.plan')
    expect(inserted).toBeDefined()
    expect(graph.edges.find(edge => edge.from === 'start')?.to).toBe(inserted?.id)
    expect(graph.edges.find(edge => edge.from === inserted?.id)?.to).toBe('worker')
  })

  it('copies, pastes, duplicates and lays out selected nodes', async () => {
    const wrapper = await openDesigner()
    const canvas = wrapper.getComponent(GcNodeCanvas)
    canvas.vm.$emit('copy', ['worker'])
    canvas.vm.$emit('paste')
    await flushPromises()
    expect(wrapper.getComponent(GcNodeCanvas).props('graph').nodes).toHaveLength(4)
    canvas.vm.$emit('duplicate', ['worker'])
    await flushPromises()
    expect(wrapper.getComponent(GcNodeCanvas).props('graph').nodes).toHaveLength(5)
    canvas.vm.$emit('layout')
    await flushPromises()
    const positions = wrapper.getComponent(GcNodeCanvas).props('graph').nodes.map(node => node.x)
    expect(positions).toHaveLength(5)
    expect(positions).toEqual([...positions].sort((left, right) => left - right))
  })

  it('copies, pastes and duplicates nodes from a reactive flow without clone errors', async () => {
    mocks.getFlow.mockResolvedValue(reactive(fixture()))
    const wrapper = await openDesigner()
    const canvas = wrapper.getComponent(GcNodeCanvas)
    canvas.vm.$emit('copy', ['worker'])
    canvas.vm.$emit('paste')
    await flushPromises()
    expect(wrapper.getComponent(GcNodeCanvas).props('graph').nodes).toHaveLength(4)
    canvas.vm.$emit('duplicate', ['worker'])
    await flushPromises()
    const nodes = wrapper.getComponent(GcNodeCanvas).props('graph').nodes
    expect(nodes).toHaveLength(5)
    expect(new Set(nodes.map(node => node.id)).size).toBe(nodes.length)
  })

  it('renders visual edits as YAML before opening the YAML editor', async () => {
    const wrapper = await openDesigner()
    await wrapper.get('[data-node="worker"]').trigger('click')
    await wrapper.get('[data-ui="flow.node-label"]').setValue('Visual worker')
    await wrapper.get('[data-ui="flow.editor.yaml"]').trigger('click')
    await flushPromises()
    const rendered = mocks.renderFlowYaml.mock.calls.at(-1)?.[0] as FlowDefinition
    expect(rendered.nodes).toHaveLength(3)
    expect(rendered.nodes[1]?.label).toBe('Visual worker')
    expect(wrapper.get('[data-ui="flow.yaml-editor"]').element).toBeDefined()
  })

  it('applies valid YAML and preserves the draft when YAML is invalid', async () => {
    const wrapper = await openDesigner()
    await wrapper.get('[data-ui="flow.editor.yaml"]').trigger('click')
    await flushPromises()
    const updated = fixture().draft
    updated.nodes[1].label = 'YAML worker'
    mocks.parseFlowYaml.mockResolvedValueOnce(updated)
    await wrapper.get('[data-ui="flow.yaml-editor"]').setValue('valid YAML')
    await wrapper.get('[data-ui="flow.yaml-apply"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-node="worker"]').text()).toContain('YAML worker')
    await wrapper.get('[data-ui="flow.editor.yaml"]').trigger('click')
    await flushPromises()
    const { FlowApiError } = await import('@/api/flows')
    mocks.parseFlowYaml.mockRejectedValueOnce(new FlowApiError({ code: 'flow_yaml', message: 'invalid' } as never))
    await wrapper.get('[data-ui="flow.yaml-editor"]').setValue('invalid YAML')
    await wrapper.get('[data-ui="flow.yaml-apply"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[role="alert"]').text()).toContain('YAML')
    expect(wrapper.getComponent(GcNodeCanvas).props('graph').nodes.find(node => node.id === 'worker')?.label).toBe('YAML worker')
  })

  it('marks invalid nodes and disables version save', async () => {
    const broken = fixture()
    broken.draft.edges = broken.draft.edges.filter(edge => edge.from !== 'worker')
    mocks.getFlow.mockResolvedValue(broken)
    mocks.validateFlow.mockRejectedValue(new Error('unwired'))
    const wrapper = await openDesigner()
    await flushPromises()
    expect(wrapper.find('[data-node="worker"].invalid').exists()).toBe(true)
    expect(wrapper.get('[data-ui="flow.save-version"]').attributes('disabled')).toBeDefined()
  })

  it('steps a simulation on the read-only canvas', async () => {
    const wrapper = mount(GcFlowsView)
    await flushPromises()
    await wrapper.get('[data-flow="example"] button').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="flow.tab.simulations"]').trigger('click')
    await wrapper.get('[data-ui="flow.simulate"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="flow.simulation-step"]').text()).toContain('start')
    expect(wrapper.find('.node-canvas-port').exists()).toBe(false)
    await wrapper.findAll('button').find(button => button.text() === 'Next step')?.trigger('click')
    expect(wrapper.get('[data-ui="flow.simulation-step"]').text()).toContain('worker')
  })

  it('shows unavailable library state when the store cannot open', async () => {
    mocks.listFlows.mockRejectedValue(new Error('unavailable'))
    const wrapper = mount(GcFlowsView)
    await flushPromises()
    expect(wrapper.text()).toContain('Flow library unavailable')
    expect(wrapper.find('[data-flow="example"]').exists()).toBe(false)
  })

  it('shows unavailable state when a saved flow cannot be opened', async () => {
    mocks.getFlow.mockRejectedValue(new Error('unavailable'))
    const wrapper = mount(GcFlowsView)
    await flushPromises()
    await wrapper.get('[data-flow="example"] button').trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('Flow library unavailable')
    expect(wrapper.find('[data-flow="example"]').exists()).toBe(false)
  })

  it('creates a flow from the built-in definition', async () => {
    vi.stubGlobal('crypto', { randomUUID: () => 'new-id' })
    mocks.listFlows.mockResolvedValueOnce([{ ...fixture().summary, id: 'implement-review-deliver' }])
    mocks.createFlow.mockImplementation(async (definition: FlowDefinition) => ({
      ...fixture(), summary: { ...fixture().summary, id: definition.id, name: definition.name }, draft: definition,
    }))
    const wrapper = mount(GcFlowsView)
    await flushPromises()
    await wrapper.get('[data-ui="flow.new"]').trigger('click')
    await wrapper.get('[data-ui="flow.new-name"]').setValue('New delivery')
    await wrapper.get('[data-ui="flow.create"]').trigger('click')
    await flushPromises()
    expect(mocks.createFlow).toHaveBeenCalledOnce()
    expect(mocks.createFlow.mock.calls[0]?.[0].id).toBe('flow-new-id')
    expect(wrapper.get('[data-ui="flow.tab.designer"]').attributes('aria-current')).toBe('page')
  })

  it('imports YAML and preserves library entries when import fails', async () => {
    mocks.importFlowYaml.mockRejectedValueOnce(new Error('invalid')).mockResolvedValueOnce(fixture())
    const wrapper = mount(GcFlowsView)
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === 'Import YAML')?.trigger('click')
    await wrapper.get('[data-ui="flow.import-text"]').setValue('bad')
    await wrapper.findAll('.flows-dialog button').find(button => button.text() === 'Import YAML')?.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-flow="example"]').exists()).toBe(true)
    await wrapper.findAll('.flows-dialog button').find(button => button.text() === 'Import YAML')?.trigger('click')
    await flushPromises()
    expect(mocks.importFlowYaml).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="flow.tab.designer"]').attributes('aria-current')).toBe('page')
  })

  it('archives and restores without dropping the library entry', async () => {
    mocks.archiveFlow.mockResolvedValue({ ...fixture().summary, archived: true })
    mocks.restoreFlow.mockResolvedValue(fixture().summary)
    const wrapper = mount(GcFlowsView)
    await flushPromises()
    await wrapper.get('[data-flow="example"]').findAll('button')[2]?.trigger('click')
    await flushPromises()
    expect(mocks.archiveFlow).toHaveBeenCalledWith('example')
    expect(wrapper.get('[data-flow="example"]').text()).toContain('Archived')
    await wrapper.get('[data-flow="example"]').findAll('button')[2]?.trigger('click')
    await flushPromises()
    expect(mocks.restoreFlow).toHaveBeenCalledWith('example')
    expect(wrapper.get('[data-flow="example"]').text()).toContain('Active')
  })

  it('filters the library and duplicates a flow', async () => {
    vi.stubGlobal('crypto', { randomUUID: () => 'duplicate-id' })
    mocks.duplicateFlow.mockResolvedValue({
      ...fixture(), summary: { ...fixture().summary, id: 'flow-duplicate-id' },
    })
    const wrapper = mount(GcFlowsView)
    await flushPromises()
    await wrapper.get('input[type="search"]').setValue('missing')
    expect(wrapper.find('[data-flow="example"]').exists()).toBe(false)
    await wrapper.get('input[type="search"]').setValue('example')
    expect(wrapper.find('[data-flow="example"]').exists()).toBe(true)
    await wrapper.get('[data-flow="example"]').findAll('button')[1]?.trigger('click')
    await flushPromises()
    expect(mocks.duplicateFlow).toHaveBeenCalledWith('example', 'flow-duplicate-id', 'Example flow copy')
  })

  it('copies a saved version to the draft and shows its YAML', async () => {
    const saved = fixture()
    saved.versions = [{ number: 1, definition: structuredClone(saved.draft) }]
    saved.versions[0]!.definition.nodes[1]!.label = 'Version worker'
    mocks.getFlow.mockResolvedValue(saved)
    mocks.exportFlowYaml.mockResolvedValue('version: 1')
    const wrapper = mount(GcFlowsView)
    await flushPromises()
    await wrapper.get('[data-flow="example"] button').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="flow.tab.versions"]').trigger('click')
    await wrapper.findAll('.flows-version button')[1]?.trigger('click')
    await flushPromises()
    expect(wrapper.get('.flows-version pre').text()).toContain('version: 1')
    await wrapper.findAll('.flows-version button')[0]?.trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-node="worker"]').text()).toContain('Version worker')
  })
})
