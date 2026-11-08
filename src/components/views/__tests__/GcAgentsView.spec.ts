import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest'
import { computed } from 'vue'

import GcAgentsView from '@/components/views/GcAgentsView.vue'
import { AgentBusApiError } from '@/api/agentBus'
import { AGENT_BUS_COPY, AGENT_BUS_MAILBOX_POLL_MS } from '@/constants/agentBus'
import { MODEL_PROVIDER_TOOL_LABELS } from '@/constants/settings'
import { AGENT_EGRESS_DENIAL_COPY, AGENT_HISTORY_CHUNK_MAX_BYTES, AGENT_MAP_COPY, AGENT_RUN_COPY, AGENT_RUN_FAILURE_STAGES, AGENT_RUN_MESSAGE_IDENTITY, AGENT_RUN_PAGE_LIMIT, AGENT_RUN_SHORT_ID_LENGTH, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY } from '@/constants/agentRuns'
import { FLOW_COPY } from '@/constants/flows'
import { REFRESH_COPY } from '@/constants/repositoryRefresh'
import { SANDBOX_FALLBACK_REASONS } from '@/constants/settings'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useAgentRunsStore } from '@/stores/agentRuns'
import type { AgentRun, IpcErrorCode } from '@/types/generated/bindings'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { AGENT_TEST_REPOSITORY, agentEvent, agentOwners, agentReplay, agentRun } from '@/tests/support/agentRunFixtures'
import { commitSha, makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'

const WAITING_RESET_AT_MS = Date.UTC(2026, 9, 7, 12)
const OTHER_REPOSITORY = '/work/other-repository'
const LOCAL_REVIEW_ID = 'review-one'
const PROVIDER_REVIEW_NUMBER = 1
const ORIGIN_DISPLAY_NAME = 'Ada Reviewer'
const ORIGIN_PROVIDER = 'OpenAI'
const ORIGIN_TICKET_REF = 'NGG-1729'
const SECOND_RUN_ID = '12345678000000000000000000000002'
const AUTHOR_RUN_UUID = '00000000-0000-0000-0000-000000000001'

const mocks = vi.hoisted(() => ({
  listAgentRuns: vi.fn(), getAgentRun: vi.fn(), getAgentRunReplay: vi.fn(),
  getAgentRunStats: vi.fn(),
  getAgentRunDetail: vi.fn(), getModelPoolObservability: vi.fn(), readAgentArtifactChunk: vi.fn(),
  listAgentWorktreeOwners: vi.fn(), subscribeAgentRuns: vi.fn(),
  pauseAgentRun: vi.fn(), resumeAgentRun: vi.fn(), cancelAgentRun: vi.fn(),
  startAgentRun: vi.fn(),
}))

const environmentMocks = vi.hoisted(() => ({
  getAgentEnvironmentStatus: vi.fn(), rebuildAgentEnvironment: vi.fn(), pruneAgentEnvironments: vi.fn(),
}))

const busMocks = vi.hoisted(() => ({
  getAgentBusMailboxes: vi.fn(), setAgentBusMailboxMode: vi.fn(),
  listAgentBusHeldDeliveries: vi.fn(), releaseAgentBusHeldDelivery: vi.fn(),
  listBusInbox: vi.fn(), listRecentBusInbox: vi.fn(), sendBusMessage: vi.fn(),
  getBusMailboxMode: vi.fn(), releaseHeldBusDelivery: vi.fn(), setBusMailboxMode: vi.fn(), subscribeBusChanges: vi.fn(),
}))

const flowMocks = vi.hoisted(() => ({ getFlowExecutionForRun: vi.fn() }))

const commands = vi.hoisted(() => ({
  issueJobSequence: vi.fn(),
  publishAgentAuthor: vi.fn(),
  resolveReviewTabRepository: vi.fn(), resolveReviewPullRequestId: vi.fn(),
  getWorktreeState: vi.fn(),
  getRepositorySettings: vi.fn(),
  getAgentSettingsStatus: vi.fn(),
  getModelProviderSnapshot: vi.fn(),
}))

vi.mock('@/api/agentRuns', () => ({ ...mocks, AgentRunApiError: class extends Error {} }))
vi.mock('@/api/agentEnvironment', () => environmentMocks)
vi.mock('@/api/flows', () => flowMocks)
vi.mock('@/api/agentBus', () => ({
  ...busMocks,
  AgentBusApiError: class extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
}))
vi.mock('@/components/organisms/GcFlowsView.vue', () => ({
  default: { props: ['runId', 'runDetail', 'runHistoryPhase', 'showRun', 'busPrincipalId'],
    emits: ['openRun', 'openWorkbench'],
    setup: () => {
      const runs = useAgentRunsStore()
      return { visibleRuns: computed(() => runs.phase === 'ready' ? Object.values(runs.runs) : []), runsPhase: computed(() => runs.phase) }
    },
    template: '<div data-ui="agent-workspace.flows">Flow library<aside class="agents-flow-list"><button v-for="run in visibleRuns" :key="run.runId" @click="$emit(\'openRun\', run.runId)">{{ run.displayName || run.kind }} {{ run.runId }}</button><p v-if="visibleRuns.length === 0">{{ runsPhase }}</p></aside><div class="agents-flow-main"><span v-if="showRun" data-ui="agent-workspace.flows.state">{{ runHistoryPhase }}</span><span v-if="showRun && runDetail" data-ui="agent-workspace.flows.steps">{{ runId }} {{ runDetail.steps[0]?.kind }} {{ runDetail.artifacts[0]?.kind }}</span><button v-if="showRun && visibleRuns.some(run => run.runId === runId)" data-ui="agent-workspace.flows.open-workbench" @click="$emit(\'openWorkbench\')">Open in Workbench</button></div></div>' },
}))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(commands) }
})

enableAutoUnmount(afterEach)
afterEach(() => { vi.unstubAllGlobals() })
let jobSequence = 0
beforeEach(() => {
  jobSequence = 0
  flowMocks.getFlowExecutionForRun.mockReset()
  flowMocks.getFlowExecutionForRun.mockResolvedValue(null)
  for (const mock of Object.values(mocks)) mock.mockReset()
  for (const mock of Object.values(environmentMocks)) mock.mockReset()
  environmentMocks.getAgentEnvironmentStatus.mockResolvedValue({
    configured: false, snapshotKey: null, cached: false, entries: 0, bytes: 0, budgetBytes: 0,
  })
  for (const mock of Object.values(busMocks)) mock.mockReset()
  busMocks.getAgentBusMailboxes.mockResolvedValue([])
  busMocks.setAgentBusMailboxMode.mockResolvedValue(undefined)
  busMocks.listAgentBusHeldDeliveries.mockResolvedValue({ rows: [], nextSeq: 0, hasMore: false })
  busMocks.releaseAgentBusHeldDelivery.mockResolvedValue(undefined)
  for (const mock of Object.values(commands)) mock.mockReset()
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  mocks.listAgentRuns.mockResolvedValue({ rows: [agentRun()], nextCursor: null })
  mocks.getAgentRunStats.mockResolvedValue({ state: 'ready', value: { repositoryId: AGENT_TEST_REPOSITORY, byAgentType: [] } })
  mocks.getAgentRunReplay.mockResolvedValue(agentReplay())
  mocks.getAgentRunDetail.mockResolvedValue({ run: agentRun(), worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
  mocks.getModelPoolObservability.mockResolvedValue('unavailable')
  mocks.listAgentWorktreeOwners.mockResolvedValue(agentOwners())
  mocks.subscribeAgentRuns.mockResolvedValue(vi.fn())
  mocks.pauseAgentRun.mockResolvedValue(agentRun({ state: 'paused', revision: 5 }))
  mocks.resumeAgentRun.mockResolvedValue(agentRun({ state: 'running', revision: 6 }))
  mocks.cancelAgentRun.mockResolvedValue(agentRun({ state: 'cancelled', revision: 7 }))
  busMocks.listBusInbox.mockResolvedValue({ rows: [], nextSeq: 0, hasMore: false })
  busMocks.listRecentBusInbox.mockResolvedValue({ rows: [], nextSeq: 0, hasMore: false })
  busMocks.getBusMailboxMode.mockResolvedValue('accept')
  busMocks.subscribeBusChanges.mockResolvedValue(vi.fn().mockResolvedValue(undefined))
  commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: {
    localRepositoryId: 'local-repository', repoPath: AGENT_TEST_REPOSITORY, grantRecoveryCount: 0,
  } })
  commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pull-request' })
  commands.getRepositorySettings.mockResolvedValue({ status: 'ok', data: {
    structuralMergeEnabled: true, osSandboxAgentsEnabled: false,
  } })
  commands.getAgentSettingsStatus.mockResolvedValue({ status: 'ok', data: {
    codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: 'microVm', fallbackReason: null,
    mcpEndpointEnabled: false, mcpEndpointAddress: null,
  } })
})

function mountView(path: string | null = AGENT_TEST_REPOSITORY, targetRunId: string | null = null,
  options: { repositoryTab?: boolean } = {}) {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  if (options.repositoryTab && path !== null) useWorkspaceStore(pinia).openRepositoryTab(path)
  repository.repoPath = path
  if (targetRunId !== null) useShellStore(pinia).openAgentRun(targetRunId)
  const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia], stubs: { teleport: true } } })
  return { wrapper, repository, pinia }
}

async function publishLiveFailure(failure: AgentRun['failure']) {
  const view = mountView()
  await flushPromises()
  expect(useMessagesStore(view.pinia).items.filter(item => item.failure?.kind === 'agent-run')).toHaveLength(0)
  mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'failed', revision: 5, failure }))
  const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
  receive(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
  await flushPromises()
  return view
}

function firstEgressArtifactPage() {
  const artifacts = Array.from({ length: AGENT_RUN_PAGE_LIMIT }, (_, index) => ({
    id: (index + 1).toString(16).padStart(32, '0'), runId: agentRun().runId,
    stepSequence: null, kind: 'snapshot', sha256Hex: 'a'.repeat(64), sizeBytes: 0,
    createdAtMs: index, expiresAtMs: null,
  }))
  const lastArtifactId = artifacts.at(-1)?.id ?? null
  expect(artifacts.length).toBeGreaterThan(0)
  expect(lastArtifactId).not.toBeNull()
  return { run: agentRun(), worktreeAvailability: 'none', steps: [], artifacts,
    nextStepSequence: null, nextArtifactId: lastArtifactId }
}

describe('GcAgentsView', () => {
  it('shows the repository basename as a navigation chip and a short run search prompt', async () => {
    const { wrapper, pinia } = mountView()
    await flushPromises()
    const chip = wrapper.get('[data-ui="agent-workspace.repository"]')
    expect(chip.text()).toBe('repository')
    expect(chip.attributes('title')).toBe(AGENT_TEST_REPOSITORY)
    expect(chip.classes()).toContain('border')
    expect(wrapper.get('[data-ui="agent-workspace.search"]').attributes('placeholder')).toBe(AGENT_WORKBENCH_COPY.searchRuns)
    await chip.trigger('click')
    expect(useShellStore(pinia).activeView).toBe('pullRequests')
  })
  it('shows coalesced denial counts and overflow from run history', async () => {
    mocks.getAgentRunDetail.mockResolvedValue({
      run: agentRun(), worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [{ host: 'api.example.test', port: 443, reason: 'hostNotAllowed',
        count: 4, firstSeenAtMs: 1, lastSeenAtMs: 8 }], egressDenialOverflow: 3,
    })
    const { wrapper, pinia } = mountView()
    await flushPromises()
    const entries = useMessagesStore(pinia).items
    expect(entries.some(item => item.detail === 'api.example.test:443'
      && item.text === AGENT_EGRESS_DENIAL_COPY.reasons.hostNotAllowed)).toBe(true)
    expect(entries.some(item => item.text === AGENT_EGRESS_DENIAL_COPY.overflow(3))).toBe(true)
    expect(wrapper.find('[data-ui="agent-workspace.egress-denied"]').exists()).toBe(false)
    expect(mocks.readAgentArtifactChunk).not.toHaveBeenCalled()
  })

  it('shows a denied egress host and reason after replay without showing request secrets', async () => {
    const artifactId = 'e'.repeat(32)
    const host = 'api.example.test'
    const reason = 'hostNotAllowed'
    const payload = JSON.stringify({ host, reason, url: 'https://api.example.test/private?token=secret' })
    const detail = { run: agentRun({ state: 'running', revision: 5 }), worktreeAvailability: 'removed',
      steps: [], artifacts: [{ id: artifactId, runId: agentRun().runId, stepSequence: null,
        kind: 'egress-denied', sha256Hex: 'a'.repeat(64), sizeBytes: new TextEncoder().encode(payload).length,
        createdAtMs: 2, expiresAtMs: null }], nextStepSequence: null, nextArtifactId: null }
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun()], nextCursor: null })
      .mockResolvedValue({ rows: [detail.run], nextCursor: null })
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun(), worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
    }).mockResolvedValue(detail)
    mocks.getAgentRun.mockResolvedValue(detail.run)
    mocks.readAgentArtifactChunk.mockResolvedValue({ artifactId, offset: 0,
      bytes: Array.from(new TextEncoder().encode(payload)), eof: true })
    mocks.getAgentRunReplay.mockResolvedValueOnce(agentReplay()).mockResolvedValue(agentReplay({ events: [agentEvent({
      state: 'running', revision: 5, sequence: 1,
    })], nextSequence: 1 }))
    const first = mountView()
    await flushPromises()
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ state: 'running', revision: 5, sequence: 1 }))
    await flushPromises()
    expect(useMessagesStore(first.pinia).items.some(item => item.detail === host
      && item.text === AGENT_EGRESS_DENIAL_COPY.reasons.hostNotAllowed)).toBe(true)
    expect(first.wrapper.text()).not.toContain('private')
    expect(first.wrapper.text()).not.toContain('secret')
    first.wrapper.unmount()
    const reopened = mountView()
    await flushPromises()
    expect(useMessagesStore(reopened.pinia).items.some(item => item.detail === host
      && item.text === AGENT_EGRESS_DENIAL_COPY.reasons.hostNotAllowed)).toBe(true)
  })

  it('shows unavailable egress detail when a recorded artifact is missing', async () => {
    mocks.getAgentRunDetail.mockResolvedValue({
      run: agentRun(), worktreeAvailability: 'missing', steps: [],
      artifacts: [{ id: 'e'.repeat(32), runId: agentRun().runId, stepSequence: null,
        kind: 'egress-denied', sha256Hex: 'a'.repeat(64), sizeBytes: 20,
        createdAtMs: 2, expiresAtMs: null }], nextStepSequence: null, nextArtifactId: null,
    })
    mocks.readAgentArtifactChunk.mockRejectedValue(new Error('Artifact missing'))
    const { wrapper, pinia } = mountView()
    await flushPromises()
    expect(useMessagesStore(pinia).items.some(item => item.text === AGENT_EGRESS_DENIAL_COPY.unavailable)).toBe(true)
    expect(wrapper.text()).not.toContain('Artifact missing')
  })

  it('loads a denied egress host and reason from a later artifact page', async () => {
    const first = firstEgressArtifactPage()
    const artifactId = 'f'.repeat(32)
    const host = 'later.example.test'
    const payload = JSON.stringify({ host, reason: 'hostNotAllowed' })
    mocks.getAgentRunDetail.mockResolvedValueOnce(first).mockResolvedValueOnce({
      run: agentRun(), worktreeAvailability: 'none', steps: [],
      artifacts: [{ id: artifactId, runId: agentRun().runId, stepSequence: null,
        kind: 'egress-denied', sha256Hex: 'b'.repeat(64), sizeBytes: new TextEncoder().encode(payload).length,
        createdAtMs: AGENT_RUN_PAGE_LIMIT + 1, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null,
    })
    mocks.readAgentArtifactChunk.mockResolvedValue({ artifactId, offset: 0,
      bytes: Array.from(new TextEncoder().encode(payload)), eof: true })
    const { pinia } = mountView()
    await flushPromises()
    expect(mocks.getAgentRunDetail).toHaveBeenCalledWith(agentRun().runId, null, first.nextArtifactId)
    expect(useMessagesStore(pinia).items.some(item => item.detail === host
      && item.text === AGENT_EGRESS_DENIAL_COPY.reasons.hostNotAllowed)).toBe(true)
  })

  it('shows unavailable egress detail when a later artifact page cannot be read', async () => {
    const first = firstEgressArtifactPage()
    mocks.getAgentRunDetail.mockResolvedValueOnce(first).mockRejectedValueOnce(new Error('Page unavailable'))
    const { wrapper, pinia } = mountView()
    await flushPromises()
    expect(mocks.getAgentRunDetail).toHaveBeenCalledWith(agentRun().runId, null, first.nextArtifactId)
    expect(useMessagesStore(pinia).items.some(item => item.text === AGENT_EGRESS_DENIAL_COPY.unavailable)).toBe(true)
    expect(wrapper.text()).not.toContain('Page unavailable')
  })

  it('uses kind and short ID for unnamed runs in Workbench, Map and Flows', async () => {
    const local = agentRun()
    const author = agentRun({ runId: SECOND_RUN_ID, kind: 'author', createdAtMs: 0 })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [local, author], nextCursor: null })
    const localTitle = `${AGENT_WORKBENCH_COPY.runKinds.localTask} · ${local.runId.slice(0, AGENT_RUN_SHORT_ID_LENGTH)}`
    const authorTitle = `${AGENT_WORKBENCH_COPY.runKinds.author} · ${author.runId.slice(0, AGENT_RUN_SHORT_ID_LENGTH)}`
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get(`[data-ui="agent-workspace.run.${local.runId}"] strong`).text()).toBe(localTitle)
    expect(wrapper.get(`[data-ui="agent-workspace.run.${author.runId}"] strong`).text()).toBe(authorTitle)
    expect(wrapper.get('.agents-detail-name h3').text()).toBe(localTitle)
    expect(wrapper.findAll('.agents-facts .gc-surface')).toHaveLength(3)
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    const mapTitles = wrapper.findAll('button.agents-map-node.run strong')
    expect(mapTitles).toHaveLength(2)
    expect(wrapper.get(`[data-node-id="run:${local.runId}"] strong`).text()).toBe(localTitle)
    expect(wrapper.get(`[data-node-id="run:${author.runId}"] strong`).text()).toBe(authorTitle)
    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    const flowRuns = wrapper.findAll('.agents-flow-list button')
    expect(flowRuns).toHaveLength(2)
    expect(flowRuns.map(run => run.text())).toEqual(expect.arrayContaining([expect.stringContaining(local.runId), expect.stringContaining(author.runId)]))
  })

  it('finds runs by visible name, provider and ticket', async () => {
    const named = agentRun({ displayName: ORIGIN_DISPLAY_NAME, provider: ORIGIN_PROVIDER, ticketRef: ORIGIN_TICKET_REF })
    const other = agentRun({ runId: SECOND_RUN_ID, kind: 'author', createdAtMs: 0 })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [named, other], nextCursor: null })
    const { wrapper } = mountView()
    await flushPromises()
    const search = wrapper.get('[data-ui="agent-workspace.search"]')
    await search.setValue(ORIGIN_DISPLAY_NAME)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${named.runId}"]`).exists()).toBe(true)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${other.runId}"]`).exists()).toBe(false)
    await search.setValue(ORIGIN_PROVIDER)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${named.runId}"]`).exists()).toBe(true)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${other.runId}"]`).exists()).toBe(false)
    await search.setValue(ORIGIN_TICKET_REF)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${named.runId}"]`).exists()).toBe(true)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${other.runId}"]`).exists()).toBe(false)
    await search.setValue(AGENT_WORKBENCH_COPY.runKinds.author)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${other.runId}"]`).exists()).toBe(true)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${named.runId}"]`).exists()).toBe(false)
  })

  it('shows run origin metadata in Map, inspector and Workbench', async () => {
    const run = agentRun({ displayName: ORIGIN_DISPLAY_NAME, provider: ORIGIN_PROVIDER, ticketRef: ORIGIN_TICKET_REF })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [run], nextCursor: null })
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run, worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null,
    })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    const node = wrapper.get('button.agents-map-node.run')
    expect(node.text()).toContain(ORIGIN_DISPLAY_NAME)
    expect(node.text()).toContain(ORIGIN_PROVIDER)
    expect(node.text()).toContain(ORIGIN_TICKET_REF)
    await node.trigger('click')
    await flushPromises()
    const inspector = wrapper.get('.agents-map-inspector')
    expect(inspector.text()).toContain(ORIGIN_DISPLAY_NAME)
    expect(inspector.text()).toContain(ORIGIN_PROVIDER)
    expect(inspector.text()).toContain(ORIGIN_TICKET_REF)
    await inspector.get('button').trigger('click')
    expect(wrapper.get('.agents-detail-title').text()).toContain(ORIGIN_DISPLAY_NAME)
    expect(wrapper.get('.agents-facts').text()).toContain(ORIGIN_PROVIDER)
    expect(wrapper.get('.agents-ticket').text()).toContain(ORIGIN_TICKET_REF)
  })

  it.each([
    ['codex', MODEL_PROVIDER_TOOL_LABELS.codex],
    ['claude_code', MODEL_PROVIDER_TOOL_LABELS.claude_code],
  ] as const)('shows the %s CLI in the Provider tile for a run pinned to an account', async (tool, label) => {
    const run = agentRun({ provider: ORIGIN_PROVIDER })
    const accountId = 'account-pinned'
    const binding = { runId: run.runId, accountId, generation: 1, lane: null, vendor: null, model: null,
      version: null, takenAtMs: 1, releasedAtMs: null, limitSignal: null, limitOutcome: null }
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [run], nextCursor: null })
    mocks.getModelPoolObservability.mockResolvedValue({ available: { bindings: [binding], accounts: [], capacity: [] } })
    const accounts = [{ id: accountId, tool, label: 'Pinned', lane: 'subscription', enabled: true,
      concurrencyCap: 1, modelFamilies: [], running: 0, cooling: null, availability: 'ready', loginCommand: null }]
    commands.getModelProviderSnapshot.mockResolvedValue({ status: 'ok', data: { revision: 'r1', accounts,
      availableCapacity: 1, coolingCapacity: 0, claudeAvailable: true, codexAvailable: true } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(accounts).toHaveLength(1)
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(1)
    expect(wrapper.findAll('.agents-facts strong')[0]?.text()).toBe(label)
  })

  it.each([
    ['openai', MODEL_PROVIDER_TOOL_LABELS.codex],
    ['anthropic', MODEL_PROVIDER_TOOL_LABELS.claude_code],
  ] as const)('shows the historical %s CLI after its account is removed', async (vendor, label) => {
    const run = agentRun({ provider: ORIGIN_PROVIDER })
    const binding = { runId: run.runId, accountId: 'account-removed', generation: 1,
      lane: 'subscriptionCli', vendor, model: null, version: null,
      takenAtMs: 1, releasedAtMs: 2, limitSignal: null, limitOutcome: null }
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [run], nextCursor: null })
    mocks.getModelPoolObservability.mockResolvedValue({ available: { bindings: [binding], accounts: [], capacity: [] } })
    commands.getModelProviderSnapshot.mockResolvedValue({ status: 'ok', data: { revision: 'r1', accounts: [],
      availableCapacity: 0, coolingCapacity: 0, claudeAvailable: true, codexAvailable: true } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(1)
    expect(wrapper.findAll('.agents-facts strong')[0]?.text()).toBe(label)
  })

  it('leaves the Provider tile blank when the run has no account binding', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    expect(mocks.getModelPoolObservability).toHaveBeenCalled()
    expect(commands.getModelProviderSnapshot).not.toHaveBeenCalled()
    expect(wrapper.findAll('.agents-facts strong')[0]?.text()).toBe('')
  })

  it('marks missing origin metadata unavailable in Map and inspector', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    const node = wrapper.get('button.agents-map-node.run')
    expect(node.text()).not.toContain(AGENT_MAP_COPY.providerUnavailable)
    expect(node.text()).not.toContain(AGENT_MAP_COPY.ticketUnavailable)
    expect(node.text()).not.toContain(ORIGIN_DISPLAY_NAME)
    await node.trigger('click')
    await flushPromises()
    const inspector = wrapper.get('.agents-map-inspector')
    expect(inspector.text()).not.toContain(AGENT_WORKBENCH_COPY.unknown)
  })

  it('tracks one agent run listing and omits the inline loading note', async () => {
    let finish!: (value: { rows: AgentRun[]; nextCursor: null }) => void
    mocks.listAgentRuns.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const { wrapper, pinia } = mountView()
    await flushPromises()
    const tasks = useBackgroundTasksStore(pinia)
    const loading = tasks.tasks.filter(task => task.kind === 'agentRuns' || task.subject === AGENT_RUN_COPY.loading)
    expect(loading).toHaveLength(1)
    expect(loading[0]?.kind).toBe('agentRuns')
    expect(wrapper.text()).not.toContain(AGENT_RUN_COPY.loading)
    finish({ rows: [agentRun()], nextCursor: null })
    await vi.waitFor(() => expect(tasks.tasks.some(task => task.id === loading[0]?.id)).toBe(false))
    expect(tasks.failures.some(failure => failure.kind === 'agentRuns' && failure.subject === AGENT_RUN_COPY.loading)).toBe(false)
  })

  it('lists and releases a delivery held before switching the run inbox back to Accept', async () => {
    const runId = agentRun().runId
    let mode = 'accept'
    let held = false
    busMocks.getAgentBusMailboxes.mockImplementation(async () => [{ principalId: runId, kind: 'agentRun', mode }])
    busMocks.setAgentBusMailboxMode.mockImplementation(async (_runId, _principalId, nextMode) => {
      mode = nextMode
      if (nextMode === 'hold') held = true
    })
    busMocks.listAgentBusHeldDeliveries.mockImplementation(async () => ({
      rows: held ? [{ id: 'held-delivery', messageId: 'held-message', threadId: 'thread',
        sender: 'human', kind: 'note', state: 'held', sentAtMs: 1 }] : [],
      nextSeq: held ? 1 : 0, hasMore: false,
    }))
    busMocks.releaseAgentBusHeldDelivery.mockImplementation(async () => { held = false })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    await flushPromises()
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('accept')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.held.agentRun"]').text()).toContain('held-message')
    await wrapper.get('[data-ui="agent-mailboxes.held.agentRun"] button').trigger('click')
    await flushPromises()
    expect(busMocks.releaseAgentBusHeldDelivery).toHaveBeenCalledWith(runId, runId, 'held-delivery')
    expect(wrapper.find('[data-ui="agent-mailboxes.held.agentRun"]').exists()).toBe(false)
  })

  it('agents_view_changes_selected_inbox_mode', async () => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([
      { principalId: runId, kind: 'agentRun', mode: 'accept' },
      { principalId: 'session-principal', kind: 'agentSession', mode: 'hold' },
    ])
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledWith(runId)
    expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentSession"]').element as HTMLSelectElement).value).toBe('hold')
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentSession"]').setValue('refuse')
    await flushPromises()
    expect(busMocks.setAgentBusMailboxMode).toHaveBeenCalledWith(runId, 'session-principal', 'refuse')
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({ code: 'agent_bus_grant_denied', message: 'denied' } as ConstructorParameters<typeof AgentBusApiError>[0]))
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('refuse')
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(AGENT_BUS_COPY.modeChangeDenied)
    expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element as HTMLSelectElement).value).toBe('accept')
  })

  it('keeps the run inbox mode available when a stale session held page fails', async () => {
    const runId = agentRun().runId
    const sessionId = 'stale-session'
    busMocks.getAgentBusMailboxes.mockResolvedValue([
      { principalId: runId, kind: 'agentRun', mode: 'accept' },
      { principalId: sessionId, kind: 'agentSession', mode: 'hold' },
    ])
    busMocks.listAgentBusHeldDeliveries.mockImplementation(async (_runId, page) => {
      if (page.recipient === sessionId) {
        throw new AgentBusApiError({ code: 'agent_bus_grant_denied', message: 'stale session' })
      }
      return { rows: [], nextSeq: 0, hasMore: false }
    })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(busMocks.listAgentBusHeldDeliveries).toHaveBeenCalledTimes(2)
    expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element as HTMLSelectElement).value).toBe('accept')
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(AGENT_BUS_COPY.heldUnavailable)
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('refuse')
    await flushPromises()
    expect(busMocks.setAgentBusMailboxMode).toHaveBeenCalledWith(runId, runId, 'refuse')
  })

  it('clears selected inbox controls when a held page reports repository unavailability', async () => {
    const runId = agentRun().runId
    const sessionId = 'session-principal'
    let failHeld: (() => void) | undefined
    busMocks.getAgentBusMailboxes.mockResolvedValue([
      { principalId: runId, kind: 'agentRun', mode: 'accept' },
      { principalId: sessionId, kind: 'agentSession', mode: 'hold' },
    ])
    busMocks.listAgentBusHeldDeliveries.mockImplementation(async (_runId, page) => {
      if (page.recipient === sessionId) {
        return await new Promise((_resolve, reject) => {
          failHeld = () => reject(new AgentBusApiError({ code: 'repository_not_in_session', message: 'repository unavailable' }))
        })
      }
      return { rows: [], nextSeq: 0, hasMore: false }
    })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(busMocks.listAgentBusHeldDeliveries).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').attributes('disabled')).toBeDefined()
    expect(failHeld).toBeDefined()
    failHeld?.()
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentSession"]').exists()).toBe(false)
    expect(busMocks.setAgentBusMailboxMode).not.toHaveBeenCalled()
  })

  it('reloads the persisted mailbox mode after a revision arrives during a write', async () => {
    const runId = agentRun().runId
    let finishWrite: (() => void) | undefined
    busMocks.getAgentBusMailboxes
      .mockResolvedValueOnce([{ principalId: runId, kind: 'agentRun', mode: 'accept' }])
      .mockResolvedValueOnce([{ principalId: runId, kind: 'agentRun', mode: 'hold' }])
    busMocks.setAgentBusMailboxMode.mockImplementationOnce(() => new Promise<void>((resolve) => {
      finishWrite = resolve
    }))
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    mocks.getAgentRunDetail.mockResolvedValue({ run: agentRun({ revision: 5 }),
      worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
    mocks.getAgentRun.mockResolvedValue(agentRun({ revision: 5 }))
    receive(agentEvent({ state: 'running', revision: 5, sequence: 1 }))
    await flushPromises()
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').attributes('disabled')).toBeDefined()
    expect(finishWrite).toBeDefined()
    finishWrite?.()
    await flushPromises()
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(2)
    expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element as HTMLSelectElement).value).toBe('hold')
  })

  it('refreshes an open run inbox after a CLI mailbox revision without a run revision', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    const runId = agentRun().runId
    let persisted = { principalId: runId, kind: 'agentRun', mode: 'accept', revision: 1 }
    busMocks.getAgentBusMailboxes.mockImplementation(async () => [persisted])
    const { wrapper, pinia } = mountView()
    try {
      await flushPromises()
      await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
      await wrapper.get('[data-ui="agent-workspace.detail.messages"]').trigger('click')
      await flushPromises()
      const runRevision = useAgentRunsStore(pinia).runs[runId]?.revision
      expect(wrapper.get('[data-ui="agent-workspace.messages"]').attributes('style')).not.toContain('display: none')
      expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element as HTMLSelectElement).value).toBe('accept')
      persisted = { ...persisted, mode: 'hold', revision: 2 }
      await vi.advanceTimersByTimeAsync(AGENT_BUS_MAILBOX_POLL_MS)
      await flushPromises()
      expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(2)
      expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element as HTMLSelectElement).value).toBe('hold')
      expect(useAgentRunsStore(pinia).runs[runId]?.revision).toBe(runRevision)
      expect(busMocks.setAgentBusMailboxMode).not.toHaveBeenCalled()
    } finally {
      wrapper.unmount()
      vi.useRealTimers()
    }
  })

  it('clears a polling failure when unchanged mailboxes become available again', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    const runId = agentRun().runId
    const mailbox = { principalId: runId, kind: 'agentRun', mode: 'accept', revision: 1 }
    busMocks.getAgentBusMailboxes.mockResolvedValue([mailbox])
    const { wrapper } = mountView()
    try {
      await flushPromises()
      await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
      await flushPromises()
      busMocks.getAgentBusMailboxes.mockRejectedValueOnce(new AgentBusApiError({
        code: 'store', message: 'temporary failure',
      }))
      await vi.advanceTimersByTimeAsync(AGENT_BUS_MAILBOX_POLL_MS)
      await flushPromises()
      expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(AGENT_BUS_COPY.modeChangeFailed)
      await vi.advanceTimersByTimeAsync(AGENT_BUS_MAILBOX_POLL_MS)
      await flushPromises()
      expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(3)
      expect(wrapper.find('[data-ui="agent-mailboxes.refusal"]').exists()).toBe(false)
      expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element as HTMLSelectElement).value).toBe('accept')
    } finally {
      wrapper.unmount()
      vi.useRealTimers()
    }
  })

  it('clears selected inboxes when a mode write finds the repository unavailable', async () => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([
      { principalId: runId, kind: 'agentRun', mode: 'accept' },
    ])
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({
      code: 'repository_not_in_session', message: 'repository unavailable',
    }))
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
  })

  it('shows unavailable when the repository directory disappears after selection', async () => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([{ principalId: runId, kind: 'agentRun', mode: 'accept' }])
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({
      code: 'repo', message: 'No such file or directory',
    }))
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
  })

  it('clears stale inbox controls when repository identity changes during a mode write', async () => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([{ principalId: runId, kind: 'agentRun', mode: 'hold' }])
    busMocks.listAgentBusHeldDeliveries.mockResolvedValue({
      rows: [{ id: 'held-delivery', messageId: 'stale-message', threadId: 'thread',
        sender: 'human', kind: 'note', state: 'held', sentAtMs: 1 }],
      nextSeq: 1, hasMore: false,
    })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.held.agentRun"]').text()).toContain('stale-message')
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({
      code: 'validation', message: 'repository identity changed while the Git operation was queued',
    }))
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('accept')
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="agent-mailboxes.held.agentRun"]').exists()).toBe(false)
  })

  it.each([
    ['the selected run is removed', 'agent_run_not_found'],
    ['the selected run session disappears', 'agent_run_session_unavailable'],
    ['the selected run worktree disappears', 'agent_run_worktree_changed'],
    ['the selected repository path is replaced', 'repository_path_unavailable'],
  ] as const satisfies ReadonlyArray<readonly [string, IpcErrorCode]>)('shows unavailable and hides selected inboxes when %s', async (_situation, code) => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([{ principalId: runId, kind: 'agentRun', mode: 'accept' }])
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({ code, message: 'run unavailable' }))
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
  })

  it('refreshes selected run inboxes when a session is created or retired', async () => {
    const runId = agentRun().runId
    const runMailbox = { principalId: runId, kind: 'agentRun', mode: 'accept' }
    const sessionMailbox = { principalId: 'new-session', kind: 'agentSession', mode: 'accept' }
    busMocks.getAgentBusMailboxes
      .mockResolvedValueOnce([runMailbox])
      .mockResolvedValueOnce([runMailbox, sessionMailbox])
      .mockResolvedValueOnce([runMailbox, { ...sessionMailbox, mode: 'refuse' }])
      .mockResolvedValueOnce([runMailbox])
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentSession"]').exists()).toBe(false)
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun({ revision: 5 }),
      worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
      .mockResolvedValue({ run: agentRun({ revision: 6 }), worktreeAvailability: 'none',
        steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ revision: 5 }))
      .mockResolvedValue(agentRun({ revision: 6 }))
    receive(agentEvent({ state: 'running', revision: 5, sequence: 1 }))
    await flushPromises()
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(2)
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentSession"]').setValue('refuse')
    await flushPromises()
    expect(busMocks.setAgentBusMailboxMode).toHaveBeenCalledWith(runId, sessionMailbox.principalId, 'refuse')
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(3)
    receive(agentEvent({ state: 'running', revision: 6, sequence: 2 }))
    await flushPromises()
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(4)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentSession"]').exists()).toBe(false)
  })

  it('hides selected inboxes when the repository becomes unavailable after runs load', async () => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([
      { principalId: runId, kind: 'agentRun', mode: 'accept' },
    ])
    const { wrapper, pinia } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-mailboxes.panel"]').exists()).toBe(true)
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({
      state: 'repositoryUnavailable', value: { repositoryPath: AGENT_TEST_REPOSITORY },
    })
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    mocks.getAgentRunDetail.mockResolvedValue({ run: agentRun({ revision: 5 }),
      worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
    mocks.getAgentRun.mockResolvedValue(agentRun({ revision: 5 }))
    receive(agentEvent({ state: 'running', revision: 5, sequence: 1 }))
    await flushPromises()
    expect(useAgentRunsStore(pinia).runs[runId]).toBeDefined()
    expect(wrapper.find('[data-ui="agent-mailboxes.panel"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).not.toContain(AGENT_RUN_COPY.unavailable)
    expect(busMocks.setAgentBusMailboxMode).not.toHaveBeenCalled()
  })

  it('shows the typed unavailable mailbox state when its repository admission expires', async () => {
    busMocks.getAgentBusMailboxes.mockRejectedValueOnce(new AgentBusApiError({
      code: 'repository_not_in_session', message: 'repository unavailable',
    }))
    const runId = agentRun().runId
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-workspace.run.${runId}"]`).trigger('click')
    await flushPromises()
    const mailboxFailures = useMessagesStore().items.filter(item => item.text === AGENT_BUS_COPY.modeChangeUnavailable)
    expect(mailboxFailures).toHaveLength(1)
    expect(mailboxFailures[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
  })

  it('starts an isolated author run at the checked out commit', async () => {
    vi.stubGlobal('crypto', { randomUUID: () => AUTHOR_RUN_UUID })
    const { wrapper, repository } = mountView()
    repository.branches = [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch',
      remoteName: null, targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 }]
    mocks.startAgentRun.mockResolvedValue(agentRun({ kind: 'author' }))
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.new-task"]').trigger('click')
    await wrapper.get('[data-ui="agent-author.title"]').setValue('Agent change')
    await wrapper.get('[data-ui="agent-author.instructions"]').setValue('Implement the change and commit it')
    await wrapper.get('[data-ui="agent-author.start"]').trigger('click')
    await flushPromises()
    expect(mocks.startAgentRun).toHaveBeenCalledWith(expect.objectContaining({
      repositoryPath: AGENT_TEST_REPOSITORY,
      kind: 'author', taskRef: `author:${'a'.repeat(40)}:Agent change`, requiredIsolation: 'microVm',
      displayName: null, provider: null, ticketRef: null,
    }))
  })

  it('starts an author run with the available OS sandbox', async () => {
    commands.getAgentSettingsStatus.mockResolvedValue({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: 'osSandbox', fallbackReason: null,
      mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const { wrapper, repository } = mountView()
    repository.branches = [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch',
      remoteName: null, targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 }]
    mocks.startAgentRun.mockResolvedValue(agentRun({ kind: 'author', requiredIsolation: 'osSandbox' }))
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.new-task"]').trigger('click')
    await wrapper.get('[data-ui="agent-author.title"]').setValue('Sandbox change')
    await wrapper.get('[data-ui="agent-author.instructions"]').setValue('Implement the change')
    await wrapper.get('[data-ui="agent-author.start"]').trigger('click')
    await flushPromises()
    expect(mocks.startAgentRun).toHaveBeenCalledWith(expect.objectContaining({ requiredIsolation: 'osSandbox' }))
  })

  it('reports unavailable isolation without starting an author run', async () => {
    commands.getAgentSettingsStatus.mockResolvedValue({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: null, fallbackReason: null,
      mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const { wrapper, repository } = mountView()
    repository.branches = [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch',
      remoteName: null, targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 }]
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.new-task"]').trigger('click')
    await wrapper.get('[data-ui="agent-author.title"]').setValue('Sandbox change')
    await wrapper.get('[data-ui="agent-author.instructions"]').setValue('Implement the change')
    await wrapper.get('[data-ui="agent-author.start"]').trigger('click')
    await flushPromises()
    expect(mocks.startAgentRun).not.toHaveBeenCalled()
    expect(useMessagesStore().items.some(item => item.text === AGENT_RUN_COPY.authorIsolationUnavailable)).toBe(true)
  })

  it('reports the recorded guest image refusal when author isolation is unavailable', async () => {
    commands.getAgentSettingsStatus.mockResolvedValue({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: null, fallbackReason: 'invalidGuestDigest',
      mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const { wrapper, repository } = mountView()
    repository.branches = [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch',
      remoteName: null, targetSha: commitSha, isHead: true, upstream: null, ahead: 0, behind: 0 }]
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.new-task"]').trigger('click')
    await wrapper.get('[data-ui="agent-author.title"]').setValue('Sandbox change')
    await wrapper.get('[data-ui="agent-author.instructions"]').setValue('Implement the change')
    await wrapper.get('[data-ui="agent-author.start"]').trigger('click')
    await flushPromises()
    expect(mocks.startAgentRun).not.toHaveBeenCalled()
    const expected = `${AGENT_RUN_COPY.authorIsolationUnavailable} ${SANDBOX_FALLBACK_REASONS.invalidGuestDigest}`
    const messages = useMessagesStore().items.filter(item => item.text === expected)
    expect(messages).toHaveLength(1)
  })

  it('reports the author start step with detail and a retry in Background jobs', async () => {
    vi.stubGlobal('crypto', { randomUUID: () => AUTHOR_RUN_UUID })
    const { wrapper, repository } = mountView()
    repository.branches = [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch',
      remoteName: null, targetSha: commitSha, isHead: true, upstream: null, ahead: 0, behind: 0 }]
    const detail = `validation rejected input: repository metadata changed: RegisteredWorktreePathIdentity for worktree at ${AGENT_TEST_REPOSITORY}`
    mocks.startAgentRun.mockRejectedValueOnce(new Error(detail))
      .mockResolvedValueOnce(agentRun({ kind: 'author' }))
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.new-task"]').trigger('click')
    await wrapper.get('[data-ui="agent-author.title"]').setValue('Agent change')
    await wrapper.get('[data-ui="agent-author.instructions"]').setValue('Create docs/qa/flow-probe.md')
    await wrapper.get('[data-ui="agent-author.start"]').trigger('click')
    await flushPromises()

    const failures = useBackgroundTasksStore().failures.filter(failure => failure.identityKey === 'start')
    expect(failures).toHaveLength(1)
    expect(failures[0]).toMatchObject({ message: 'Starting the author run failed.', detail })
    expect(failures[0]?.retry).not.toBeNull()
    const messages = useMessagesStore().items.filter(message => message.text === 'Starting the author run failed.')
    expect(messages).toHaveLength(1)
    expect(messages[0]?.detail).toBe(detail)
    expect(wrapper.get('[data-ui="agent-author.form"]').text()).not.toContain(detail)

    failures[0]?.retry?.run()
    await flushPromises()
    expect(mocks.startAgentRun).toHaveBeenCalledTimes(2)
  })

  it('selects a searched run from the workbench rail', async () => {
    const other = agentRun({ runId: '00000000000000000000000000000002', kind: 'reviewer', state: 'queued', createdAtMs: 0 })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun(), other], nextCursor: null })
    mocks.getAgentRunDetail.mockImplementation(async (runId: string) => ({
      run: runId === other.runId ? other : agentRun(), worktreeAvailability: 'none',
      steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null,
    }))
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.search"]').setValue(other.runId)
    expect(wrapper.find('[data-ui="agent-workspace.run.00000000000000000000000000000001"]').exists()).toBe(false)
    await wrapper.get(`[data-ui="agent-workspace.run.${other.runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('.agents-detail-title').text()).toContain(other.runId)
    expect(mocks.getAgentRunDetail).toHaveBeenCalledWith(other.runId, null, null)
  })

  it('rejects a deep-linked run absent from the current repository list', async () => {
    const foreign = agentRun({ runId: '00000000000000000000000000000002', repositoryId: OTHER_REPOSITORY,
      kind: 'author', state: 'completed', worktreePath: '/work/foreign-agent' })
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: foreign, worktreeAvailability: 'available',
      steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
    const { wrapper, pinia } = mountView(AGENT_TEST_REPOSITORY, foreign.runId)
    await flushPromises()
    await vi.waitFor(() => expect(useAgentRunsStore(pinia).phase).toBe('ready'))
    expect(Object.values(useAgentRunsStore(pinia).runs).length).toBeGreaterThan(0)
    expect(wrapper.get('[data-ui="agent-workspace.run-unavailable"]').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    expect(wrapper.get('[data-ui="agent-workspace.open-worktree"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="agent-workspace.view-flow"]').attributes('disabled')).toBeDefined()
    expect(wrapper.find(`[data-ui="agent-author.publish.${foreign.runId}"]`).exists()).toBe(false)
    expect(wrapper.find('[data-ui="agent-history.ready"]').exists()).toBe(false)
    expect(mocks.getAgentRunDetail).not.toHaveBeenCalledWith(foreign.runId, null, null)
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    await vi.waitFor(() => {
      expect(wrapper.findAll('[data-ui="agent-workspace.map.nodes"] .agents-map-node').length).toBeGreaterThan(0)
    })
    expect(wrapper.find(`[data-node-id="run:${agentRun().runId}"]`).exists()).toBe(true)
    expect(wrapper.find(`[data-node-id="run:${foreign.runId}"]`).exists()).toBe(false)
    expect(wrapper.get('.agents-map-inspector').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    expect(wrapper.get('.agents-stats').text()).toContain('1')
    expect(wrapper.get('[data-ui="agent-workspace.metrics.inspector"]').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.flows"]').text()).not.toContain(foreign.runId)
  })

  it('shows an unavailable recorded log for an unlisted deep-linked run', async () => {
    const unlistedId = '00000000000000000000000000000002'
    const { wrapper } = mountView(AGENT_TEST_REPOSITORY, unlistedId)
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.run-unavailable"]').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('')
    expect(mocks.getAgentRunDetail).not.toHaveBeenCalledWith(unlistedId, null, null)
  })

  it('publishes one history failure when a selected run disappears from the repository list', async () => {
    const run = agentRun()
    const emptyPage = { rows: [], nextCursor: null }
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [run], nextCursor: null })
      .mockResolvedValueOnce(emptyPage).mockResolvedValueOnce(emptyPage)
    const { wrapper, pinia } = mountView(AGENT_TEST_REPOSITORY, run.runId)
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.flows.state"]').text()).toBe('ready')

    const gap = mocks.subscribeAgentRuns.mock.calls[0][3] as (afterSequence: number, nextSequence: number) => void
    gap(0, 2)
    await flushPromises()

    expect(mocks.listAgentRuns).toHaveBeenCalledTimes(2)
    expect(useAgentRunsStore(pinia).phase).toBe('ready')
    expect(wrapper.get('[data-ui="agent-workspace.flows.state"]').text()).toBe('unavailable')
    const key = AGENT_RUN_MESSAGE_IDENTITY.history(AGENT_TEST_REPOSITORY, run.runId, FLOW_COPY.runUnavailable)
    const messages = useMessagesStore(pinia).items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.filter(item => item.key === key)).toHaveLength(1)
    expect(messages.find(item => item.key === key)?.count).toBe(1)

    gap(2, 3)
    await flushPromises()
    expect(mocks.listAgentRuns).toHaveBeenCalledTimes(3)
    const refreshedMessages = useMessagesStore(pinia).items
    expect(refreshedMessages.length).toBeGreaterThan(0)
    expect(refreshedMessages.filter(item => item.key === key)).toHaveLength(1)
    expect(refreshedMessages.find(item => item.key === key)?.count).toBe(1)
  })

  it('hides cached run detail, publication and flow rows after a subscription failure', async () => {
    const run = agentRun({ kind: 'author', state: 'completed' })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [run], nextCursor: null })
    const { wrapper, pinia } = mountView(AGENT_TEST_REPOSITORY, run.runId)
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain(run.runId)
    expect(wrapper.find(`[data-ui="agent-author.publish.${run.runId}"]`).exists()).toBe(true)

    const subscriptionFailure = mocks.subscribeAgentRuns.mock.calls[0][4] as (error: Error) => void
    subscriptionFailure(new Error('subscription failed'))
    await flushPromises()

    const store = useAgentRunsStore(pinia)
    expect(store.phase).toBe('error')
    expect(store.runs[run.runId]).toBeDefined()
    expect(wrapper.get('[data-ui="agent-runs.error"]').text()).not.toContain(AGENT_RUN_COPY.failed)
    expect(wrapper.get('[data-ui="agent-workspace.run-unavailable"]').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    expect(wrapper.find('[data-ui="agent-history.ready"]').exists()).toBe(false)
    expect(wrapper.find(`[data-ui="agent-author.publish.${run.runId}"]`).exists()).toBe(false)
    expect(wrapper.find(`[data-ui="agent-workspace.run.${run.runId}"]`).exists()).toBe(false)
    expect(wrapper.find('[data-run-id]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.open-worktree"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="agent-workspace.view-flow"]').attributes('disabled')).toBeDefined()
    expect(wrapper.find('[data-ui="agent-workspace.ownership.toggle"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('')
    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.flows"]').text()).not.toContain(run.runId)
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.map"]').text()).not.toContain(AGENT_RUN_COPY.unavailable)
  })

  it('renders raw log text without template indentation', async () => {
    const log = 'first line\nsecond line'
    const artifactId = 'a'.repeat(32)
    mocks.getAgentRunDetail.mockResolvedValue({ run: agentRun(), worktreeAvailability: 'none', steps: [],
      artifacts: [{ id: artifactId, runId: agentRun().runId, stepSequence: null, kind: 'log',
        sha256Hex: 'b'.repeat(64), sizeBytes: new TextEncoder().encode(log).length, createdAtMs: 1, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null })
    mocks.readAgentArtifactChunk.mockResolvedValue({ artifactId, offset: 0,
      bytes: Array.from(new TextEncoder().encode(log)), eof: true })
    const { wrapper } = mountView()
    await flushPromises()
    const lines = wrapper.get('[data-ui="agent-workspace.console.lines"]').element.textContent ?? ''
    expect(lines).toBe(log)
    expect(lines).toBe(lines.trim())
  })

  it('shows one select-a-run empty state and no run chrome when no run exists', async () => {
    mocks.listAgentRuns.mockResolvedValue({ rows: [], nextCursor: null })
    const { wrapper } = mountView()
    await flushPromises()
    const prompts = wrapper.findAll('[data-ui="agent-tooling.prompt"]')
    expect(prompts).toHaveLength(1)
    expect(prompts[0]?.text()).toBe(AGENT_WORKBENCH_COPY.selectRun)
    expect(prompts[0]?.classes()).toContain('gc-empty-state--stage')
    expect(wrapper.findAll('[data-ui^="agent-workspace.detail."]')).toHaveLength(0)
    expect(wrapper.find('[data-ui="agent-workspace.console.lines"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="agent-workspace.messages"]').exists()).toBe(false)
  })

  it('reads recorded log artifacts into Output and filters Raw log lines', async () => {
    const log = 'booting\nexecution result\nfinished'
    const artifactId = 'a'.repeat(32)
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun(), worktreeAvailability: 'none',
      steps: [{ runId: agentRun().runId, sequence: 1, eventSequence: 1, attempt: 1, revision: 1,
        runState: 'running', kind: 'execution', state: 'succeeded', startedAtMs: 100, finishedAtMs: 150, failure: null }],
      artifacts: [{ id: artifactId, runId: agentRun().runId, stepSequence: 1,
        kind: 'run-output-1', sha256Hex: 'b'.repeat(64), sizeBytes: new TextEncoder().encode(log).length,
        createdAtMs: 150, expiresAtMs: null }], nextStepSequence: null, nextArtifactId: null })
    mocks.readAgentArtifactChunk.mockResolvedValueOnce({ artifactId, offset: 0,
      bytes: Array.from(new TextEncoder().encode(log)), eof: true })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.detail.timeline"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.detail.timeline"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('.agents-timeline').text()).toContain('execution')
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toContain('execution result')
    expect(mocks.readAgentArtifactChunk).toHaveBeenCalledWith(artifactId, 0, AGENT_HISTORY_CHUNK_MAX_BYTES)
    await wrapper.get('[data-ui="agent-workspace.console.raw"]').trigger('click')
    await wrapper.get('[data-ui="agent-workspace.log-filter"]').setValue('execution')
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('execution result')
    await wrapper.get('[data-ui="agent-workspace.log-filter"]').setValue('missing')
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('No matching lines.')
    await wrapper.get('[data-ui="agent-workspace.console.commands"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('')
    expect(useMessagesStore().items.some(item => item.text === AGENT_WORKBENCH_COPY.commandsUnavailable)).toBe(true)
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.map.console.lines"]').text()).toBe(log)
    await wrapper.get('[data-ui="agent-workspace.map.log-filter"]').setValue('execution')
    expect(wrapper.get('[data-ui="agent-workspace.map.console.lines"]').text()).toBe('execution result')
  })

  it('clears the recorded log filter when selecting another run', async () => {
    const first = agentRun()
    const second = agentRun({ runId: '00000000000000000000000000000002', createdAtMs: 0 })
    const firstArtifact = 'a'.repeat(32)
    const secondArtifact = 'b'.repeat(32)
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [first, second], nextCursor: null })
    mocks.getAgentRunDetail.mockImplementation(async (runId: string) => ({
      run: runId === first.runId ? first : second, worktreeAvailability: 'none', steps: [],
      artifacts: [{ id: runId === first.runId ? firstArtifact : secondArtifact, runId,
        stepSequence: null, kind: 'log', sha256Hex: 'c'.repeat(64), sizeBytes: 6,
        createdAtMs: 1, expiresAtMs: null }], nextStepSequence: null, nextArtifactId: null,
    }))
    mocks.readAgentArtifactChunk.mockImplementation(async (artifactId: string) => ({
      artifactId, offset: 0, bytes: Array.from(new TextEncoder().encode(artifactId === firstArtifact ? 'first!' : 'second')),
      eof: true,
    }))
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.log-filter"]').setValue('first')
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('first!')
    await wrapper.get(`[data-ui="agent-workspace.run.${second.runId}"]`).trigger('click')
    await flushPromises()
    expect((wrapper.get('[data-ui="agent-workspace.log-filter"]').element as HTMLInputElement).value).toBe('')
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('second')
  })

  it('labels the first history page as partial and loads the later step and log artifact from Latest agent update', async () => {
    const steps = Array.from({ length: AGENT_RUN_PAGE_LIMIT }, (_, index) => ({
      runId: agentRun().runId, sequence: index + 1, eventSequence: index + 1, attempt: 1, revision: 1,
      runState: 'running', kind: 'admission', state: 'succeeded', startedAtMs: 100, finishedAtMs: 150, failure: null,
    }))
    const artifacts = Array.from({ length: AGENT_RUN_PAGE_LIMIT }, (_, index) => ({
      id: (index + 1).toString(16).padStart(32, '0'), runId: agentRun().runId, stepSequence: null,
      kind: 'snapshot', sha256Hex: 'b'.repeat(64), sizeBytes: 0, createdAtMs: index, expiresAtMs: null,
    }))
    const log = 'later recorded output'
    const logId = 'f'.repeat(32)
    const lastArtifactId = AGENT_RUN_PAGE_LIMIT.toString(16).padStart(32, '0')
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun(), worktreeAvailability: 'none',
      steps, artifacts, nextStepSequence: AGENT_RUN_PAGE_LIMIT, nextArtifactId: lastArtifactId })
      .mockResolvedValue({ run: agentRun(), worktreeAvailability: 'none',
        steps: [{ ...steps[0], sequence: AGENT_RUN_PAGE_LIMIT + 1, kind: 'execution' }],
        artifacts: [{ id: logId, runId: agentRun().runId, stepSequence: AGENT_RUN_PAGE_LIMIT + 1,
          kind: 'log', sha256Hex: 'c'.repeat(64), sizeBytes: new TextEncoder().encode(log).length,
          createdAtMs: AGENT_RUN_PAGE_LIMIT + 1, expiresAtMs: null }],
        nextStepSequence: null, nextArtifactId: null })
    mocks.readAgentArtifactChunk.mockResolvedValue({ artifactId: logId, offset: 0,
      bytes: Array.from(new TextEncoder().encode(log)), eof: true })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.update-partial"]').text()).toBe(AGENT_WORKBENCH_COPY.partialSteps(AGENT_RUN_PAGE_LIMIT))
    expect(wrapper.get('.agents-facts').text()).toContain(AGENT_WORKBENCH_COPY.currentStepLoaded)
    expect(wrapper.get('[data-ui="agent-workspace.log-partial"] button').text()).toBe(AGENT_RUN_COPY.moreHistory)
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('')
    await wrapper.get('[data-ui="agent-workspace.update-more"]').trigger('click')
    await flushPromises()
    expect(mocks.getAgentRunDetail).toHaveBeenLastCalledWith(agentRun().runId, AGENT_RUN_PAGE_LIMIT, lastArtifactId)
    expect(wrapper.get('.agents-update').text()).toContain('execution · succeeded')
    expect(wrapper.find('[data-ui="agent-workspace.update-partial"]').exists()).toBe(false)
    expect(wrapper.get('.agents-facts').text()).toContain(AGENT_WORKBENCH_COPY.currentStep)
    expect(wrapper.find('[data-ui="agent-workspace.log-partial"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe(log)
  })

  it('loads the next artifact page from the log dock before claiming the log is unavailable', async () => {
    const firstId = 'a'.repeat(32)
    const logId = 'b'.repeat(32)
    const log = 'next page output'
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun(), worktreeAvailability: 'none',
      steps: [], artifacts: [{ id: firstId, runId: agentRun().runId, stepSequence: null,
        kind: 'snapshot', sha256Hex: 'c'.repeat(64), sizeBytes: 0, createdAtMs: 1, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: firstId })
      .mockResolvedValue({ run: agentRun(), worktreeAvailability: 'none', steps: [],
        artifacts: [{ id: logId, runId: agentRun().runId, stepSequence: null, kind: 'log',
          sha256Hex: 'd'.repeat(64), sizeBytes: new TextEncoder().encode(log).length,
          createdAtMs: 2, expiresAtMs: null }], nextStepSequence: null, nextArtifactId: null })
    mocks.readAgentArtifactChunk.mockResolvedValue({ artifactId: logId, offset: 0,
      bytes: Array.from(new TextEncoder().encode(log)), eof: true })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('.agents-update').text()).toContain(AGENT_WORKBENCH_COPY.noUpdateLoaded)
    expect(wrapper.get('[data-ui="agent-workspace.log-partial"] button').text()).toBe(AGENT_RUN_COPY.moreHistory)
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('')
    await wrapper.get('[data-ui="agent-workspace.log-more"]').trigger('click')
    await flushPromises()
    expect(mocks.getAgentRunDetail).toHaveBeenLastCalledWith(agentRun().runId, null, firstId)
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe(log)
  })

  it('shows the Output empty state without a message when no log artifact exists', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun(), worktreeAvailability: 'none',
      steps: [{ runId: agentRun().runId, sequence: 1, eventSequence: 1, attempt: 1, revision: 1,
        runState: 'running', kind: 'execution', state: 'succeeded', startedAtMs: 100, finishedAtMs: 150, failure: null }],
      artifacts: [], nextStepSequence: null, nextArtifactId: null })
    const { wrapper, pinia } = mountView(AGENT_TEST_REPOSITORY, null, { repositoryTab: true })
    await flushPromises()
    expect(wrapper.findAll('[data-ui="agent-workspace.console.empty"]')).toHaveLength(1)
    expect(wrapper.get('[data-ui="agent-workspace.console.empty"]').text()).toContain(AGENT_WORKBENCH_COPY.noRecordedLog)
    expect(wrapper.find('[data-ui="agent-workspace.console.lines"]').exists()).toBe(false)
    await wrapper.get('[data-ui="agent-workspace.console.raw"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.console.empty"]').text()).toContain(AGENT_WORKBENCH_COPY.noRecordedLog)
    expect(mocks.readAgentArtifactChunk).not.toHaveBeenCalled()
    expect(JSON.stringify(useBackgroundTasksStore(pinia).$state)).not.toContain(AGENT_WORKBENCH_COPY.logUnavailable)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it('shows an empty Output when only step history has more pages', async () => {
    const steps = Array.from({ length: AGENT_RUN_PAGE_LIMIT }, (_, index) => ({
      runId: agentRun().runId, sequence: index + 1, eventSequence: index + 1, attempt: 1, revision: 1,
      runState: 'running', kind: 'execution', state: 'succeeded', startedAtMs: 100, finishedAtMs: 150, failure: null,
    }))
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun(), worktreeAvailability: 'none',
      steps, artifacts: [], nextStepSequence: AGENT_RUN_PAGE_LIMIT, nextArtifactId: null })
    const { wrapper, pinia } = mountView(AGENT_TEST_REPOSITORY, null, { repositoryTab: true })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.update-partial"]').text()).toBe(AGENT_WORKBENCH_COPY.partialSteps(AGENT_RUN_PAGE_LIMIT))
    expect(wrapper.get('[data-ui="agent-workspace.console.empty"]').text()).toContain(AGENT_WORKBENCH_COPY.noRecordedLog)
    expect(wrapper.find('[data-ui="agent-workspace.log-partial"]').exists()).toBe(false)
    expect(useMessagesStore(pinia).items.some(item => item.text === AGENT_WORKBENCH_COPY.logPartial)).toBe(false)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it('shows typed log unavailability when a recorded artifact cannot be read', async () => {
    const artifactId = 'a'.repeat(32)
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun(), worktreeAvailability: 'none',
      steps: [], artifacts: [{ id: artifactId, runId: agentRun().runId, stepSequence: null,
        kind: 'log', sha256Hex: 'b'.repeat(64), sizeBytes: 3, createdAtMs: 1, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null })
    mocks.readAgentArtifactChunk.mockRejectedValueOnce(new Error('artifact unavailable'))
    const { wrapper, pinia } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.console.lines"]').text()).toBe('')
    expect(wrapper.find('[data-ui="agent-workspace.console.empty"]').exists()).toBe(false)
    expect(JSON.stringify(useMessagesStore(pinia).items)).toContain(AGENT_WORKBENCH_COPY.logUnavailable)
  })

  it('opens and closes the new task modal without dispatching a run', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-author.form"]').exists()).toBe(false)
    await wrapper.get('[data-ui="agent-workspace.new-task"]').trigger('click')
    expect(wrapper.find('[data-ui="agent-author.form"]').exists()).toBe(true)
    await wrapper.get('[data-modal-close]').trigger('click')
    expect(wrapper.find('[data-ui="agent-author.form"]').exists()).toBe(false)
    expect(mocks.startAgentRun).not.toHaveBeenCalled()
  })

  it('labels an opted-in OS sandbox as weaker before and during a run', async () => {
    commands.getRepositorySettings.mockResolvedValue({ status: 'ok', data: {
      structuralMergeEnabled: true, osSandboxAgentsEnabled: true,
    } })
    const sandboxRun = agentRun({ actualIsolation: 'osSandbox' })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [sandboxRun], nextCursor: null })
    mocks.getAgentRunDetail.mockResolvedValue({ run: sandboxRun, worktreeAvailability: 'none',
      steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
    const { wrapper, repository } = mountView()
    repository.branches = [{ ...makeBranch('main', commitSha), isHead: true }]
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.new-task"]').trigger('click')
    expect(wrapper.find('[data-ui="agent-author.os-sandbox-warning"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes('weaker'))).toBe(true)
    await wrapper.get('[data-modal-close]').trigger('click')
    expect(wrapper.text()).toContain(AGENT_WORKBENCH_COPY.osSandboxIsolation)
  })

  it('tracks agent loading through Background tasks', async () => {
    let finish: ((value: ReturnType<typeof agentOwners>) => void) | undefined
    mocks.listAgentWorktreeOwners.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const { pinia } = mountView()
    expect(useBackgroundTasksStore(pinia).tasks.some(task => task.kind === 'agentRuns')).toBe(true)
    expect(finish).toBeDefined()
    finish?.(agentOwners())
    await flushPromises()
    expect(useBackgroundTasksStore(pinia).tasks.some(task => task.kind === 'agentRuns')).toBe(false)
  })

  it('tracks Retry loading through Background tasks', async () => {
    mocks.listAgentWorktreeOwners.mockRejectedValueOnce(new Error('unavailable'))
    const { wrapper, pinia } = mountView()
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-runs.error"]').exists()).toBe(true)
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.failures.filter(failure => failure.kind === 'agentRuns' && failure.subject === AGENT_RUN_COPY.loading)).toHaveLength(1)
    let finish: ((value: ReturnType<typeof agentOwners>) => void) | undefined
    mocks.listAgentWorktreeOwners.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    expect(wrapper.find('[data-ui="agent-runs.error"] button').exists()).toBe(false)
    const failure = useMessagesStore(pinia).items.find(item => item.text === 'unavailable')
    expect(failure?.action).toBeDefined()
    const retry = failure?.action?.run()
    await flushPromises()
    expect(tasks.tasks.some(task => task.kind === 'agentRuns')).toBe(true)
    expect(finish).toBeDefined()
    finish?.(agentOwners())
    await retry
    await flushPromises()
    expect(tasks.tasks.some(task => task.kind === 'agentRuns')).toBe(false)
    expect(tasks.failures.some(failure => failure.kind === 'agentRuns' && failure.subject === AGENT_RUN_COPY.loading)).toBe(false)
  })

  it('keeps the mailbox inside the Messages detail tab', async () => {
    busMocks.getAgentBusMailboxes.mockResolvedValue([{ principalId: agentRun().runId, kind: 'agentRun', mode: 'accept' }])
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.messages"]').attributes('style')).toContain('display: none')
    await wrapper.get('[data-ui="agent-workspace.detail.messages"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.messages"]').attributes('style')).not.toContain('display: none')
    expect(wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element).toBeInstanceOf(HTMLSelectElement)
  })

  it('expands worktree ownership in the rail and opens its run', async () => {
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'available', value: { rows: [{
      worktree: { path: '/work/agent', branchName: null, headOid: null, locked: false, lockReason: null, prunable: false },
      owner: { repositoryId: AGENT_TEST_REPOSITORY, worktreeId: '00000000000000000000000000000002',
        worktreePath: '/work/agent', runId: agentRun().runId, state: 'running' }, availability: 'available',
    }] } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.ownership.toggle"]').attributes('aria-expanded')).toBe('false')
    await wrapper.get('[data-ui="agent-workspace.ownership.toggle"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.ownership.toggle"]').attributes('aria-expanded')).toBe('true')
    expect(wrapper.get('[data-ui="agent-runs.worktrees"]').text()).toContain('/work/agent')
    await wrapper.get(`[data-ui="agent-runs.owner.${agentRun().runId}"]`).trigger('click')
    expect(wrapper.get('.agents-detail-title').text()).toContain(agentRun().runId)
  })

  it('uses recorded run dates for the throughput column', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ createdAtMs: Date.UTC(2026, 9, 7) })], nextCursor: null })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    expect(wrapper.get('.agents-metrics-columns').text()).toContain('2026-10-07')
    expect(wrapper.get('.agents-metrics-columns').text()).toContain('Runs started per day')
  })

  it('shows repository agent type success duration and unavailable cost', async () => {
    mocks.getAgentRunStats.mockResolvedValueOnce({ state: 'ready', value: {
      repositoryId: AGENT_TEST_REPOSITORY,
      byAgentType: [{
        kind: 'reviewer', runCount: 3, completedCount: 1, failedCount: 1, cancelledCount: 0,
        activeCount: 1, totalDurationMs: 500, measuredDurationCount: 2,
        inputTokens: null, outputTokens: null, cachedInputTokens: null, cacheCreationInputTokens: null,
        measuredUsageCount: 0,
        costMicrosUsd: null, measuredCostCount: 0,
      }],
    } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    await flushPromises()
    const section = wrapper.get('[data-ui="agent-workspace.metrics.types"]')
    expect(section.text()).toContain('Review')
    expect(section.text()).toContain('50%')
    expect(section.text()).toContain('250 ms')
    expect(section.text()).not.toContain(AGENT_WORKBENCH_COPY.costUnavailable)
    expect(section.text()).not.toContain(`${AGENT_WORKBENCH_COPY.inputTokens}: ${AGENT_WORKBENCH_COPY.tokensUnavailable}`)
    expect(section.text()).not.toContain(`${AGENT_WORKBENCH_COPY.outputTokens}: ${AGENT_WORKBENCH_COPY.tokensUnavailable}`)
    expect(section.text()).not.toContain(`${AGENT_WORKBENCH_COPY.cachedInputTokens}: ${AGENT_WORKBENCH_COPY.tokensUnavailable}`)
    expect(section.text()).not.toContain(`${AGENT_WORKBENCH_COPY.cacheCreationInputTokens}: ${AGENT_WORKBENCH_COPY.tokensUnavailable}`)
    expect(section.text()).toContain(`0 / 3 ${AGENT_WORKBENCH_COPY.reportedUsageRuns}`)
    expect(mocks.getAgentRunStats).toHaveBeenCalledWith(AGENT_TEST_REPOSITORY)
  })

  it('shows a typed unavailable statistics state without stale repository data', async () => {
    const { wrapper, repository } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    await flushPromises()
    mocks.getAgentRunStats.mockResolvedValueOnce({ state: 'repositoryUnavailable' })
    repository.repoPath = OTHER_REPOSITORY
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-workspace.metrics.types"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.metrics.types-unavailable"]').text())
      .not.toContain(AGENT_WORKBENCH_COPY.statsUnavailable)
  })

  it('hides loaded metric counts when repository statistics become unavailable', async () => {
    mocks.getAgentRunStats.mockResolvedValueOnce({ state: 'repositoryUnavailable' })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.agents-stats').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.metrics.types-unavailable"]').text())
      .not.toContain(AGENT_WORKBENCH_COPY.statsUnavailable)
    expect(wrapper.find('[data-ui="agent-workspace.metrics.types"]').exists()).toBe(false)
    expect(wrapper.get('.agents-metrics-columns').text()).not.toContain(AGENT_WORKBENCH_COPY.whereWorkRan)
  })

  it('shows reported tokens and amount for an agent type', async () => {
    mocks.getAgentRunStats.mockResolvedValueOnce({ state: 'ready', value: {
      repositoryId: AGENT_TEST_REPOSITORY,
      byAgentType: [{
        kind: 'reviewer', runCount: 1, completedCount: 1, failedCount: 0, cancelledCount: 0,
        activeCount: 0, totalDurationMs: 100, measuredDurationCount: 1,
        inputTokens: 12, outputTokens: 4, cachedInputTokens: 3, cacheCreationInputTokens: 2,
        measuredUsageCount: 1,
        costMicrosUsd: 125000, measuredCostCount: 1,
      }],
    } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    await flushPromises()
    const section = wrapper.get('[data-ui="agent-workspace.metrics.types"]')
    expect(section.text()).toContain(`${AGENT_WORKBENCH_COPY.inputTokens}: 12`)
    expect(section.text()).toContain(`${AGENT_WORKBENCH_COPY.outputTokens}: 4`)
    expect(section.text()).toContain(`${AGENT_WORKBENCH_COPY.cachedInputTokens}: 3`)
    expect(section.text()).toContain(`${AGENT_WORKBENCH_COPY.cacheCreationInputTokens}: 2`)
    expect(section.text()).toContain(`1 / 1 ${AGENT_WORKBENCH_COPY.reportedUsageRuns}`)
    expect(section.text()).toMatch(/0[.,]125/)
    expect(section.text()).not.toContain(AGENT_WORKBENCH_COPY.costUnavailable)
  })

  it('shows reported zero tokens separately from unreported usage', async () => {
    mocks.getAgentRunStats.mockResolvedValueOnce({ state: 'ready', value: {
      repositoryId: AGENT_TEST_REPOSITORY,
      byAgentType: [{
        kind: 'reviewer', runCount: 2, completedCount: 1, failedCount: 0, cancelledCount: 0,
        activeCount: 1, totalDurationMs: 100, measuredDurationCount: 1,
        inputTokens: 0, outputTokens: 0, cachedInputTokens: 0, cacheCreationInputTokens: 0,
        measuredUsageCount: 1, costMicrosUsd: null, measuredCostCount: 0,
      }],
    } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    await flushPromises()
    const section = wrapper.get('[data-ui="agent-workspace.metrics.types"]')
    expect(section.text()).toContain(`${AGENT_WORKBENCH_COPY.inputTokens}: 0`)
    expect(section.text()).toContain(`${AGENT_WORKBENCH_COPY.outputTokens}: 0`)
    expect(section.text()).toContain(`1 / 2 ${AGENT_WORKBENCH_COPY.reportedUsageRuns}`)
    expect(section.text()).not.toContain(AGENT_WORKBENCH_COPY.tokensUnavailable)
  })

  it('shows omitted token fields as unreported when other usage is measured', async () => {
    mocks.getAgentRunStats.mockResolvedValueOnce({ state: 'ready', value: {
      repositoryId: AGENT_TEST_REPOSITORY,
      byAgentType: [{
        kind: 'reviewer', runCount: 1, completedCount: 1, failedCount: 0, cancelledCount: 0,
        activeCount: 0, totalDurationMs: 100, measuredDurationCount: 1,
        inputTokens: 0, outputTokens: null, cachedInputTokens: null, cacheCreationInputTokens: null,
        measuredUsageCount: 1, costMicrosUsd: null, measuredCostCount: 0,
      }],
    } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    await flushPromises()
    const section = wrapper.get('[data-ui="agent-workspace.metrics.types"]')
    expect(section.text()).toContain(`${AGENT_WORKBENCH_COPY.inputTokens}: 0`)
    expect(section.text()).not.toContain(`${AGENT_WORKBENCH_COPY.outputTokens}: ${AGENT_WORKBENCH_COPY.tokensUnavailable}`)
    expect(section.text()).not.toContain(`${AGENT_WORKBENCH_COPY.cachedInputTokens}: ${AGENT_WORKBENCH_COPY.tokensUnavailable}`)
    expect(section.text()).not.toContain(`${AGENT_WORKBENCH_COPY.cacheCreationInputTokens}: ${AGENT_WORKBENCH_COPY.tokensUnavailable}`)
  })

  it('renders the metrics panel content without an inert template element', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    const panel = wrapper.get('[data-ui="agent-workspace.metrics"]')
    expect(panel.findAll('template')).toHaveLength(0)
    expect(panel.findAll('.agents-stats > *').length).toBeGreaterThan(0)
    expect(panel.get('.agents-stats').text()).toContain(AGENT_WORKBENCH_COPY.runLedger)
    expect(panel.find('.agents-metrics-columns').exists()).toBe(true)
  })

  it('renders four KPI tiles directly inside the metrics stats grid', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    const stats = wrapper.get('[data-ui="agent-workspace.metrics.stats"]')
    expect(stats.classes()).toContain('agents-stats')
    const tiles = stats.findAll('.gc-surface--island')
    expect(tiles).toHaveLength(4)
    expect(tiles.every(tile => tile.element.parentElement === stats.element)).toBe(true)
    expect(tiles.map(tile => tile.get('small').text())).toEqual([
      AGENT_WORKBENCH_COPY.runLedger,
      AGENT_RUN_COPY.groups.running,
      AGENT_WORKBENCH_COPY.attention,
      AGENT_RUN_COPY.groups.queued,
    ])
  })

  it('shows the accessible run list until the shared canvas is mounted', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    const nodes = wrapper.findAll('[data-ui="agent-workspace.map.nodes"] .agents-map-node')
    expect(nodes.length).toBeGreaterThan(0)
    expect(nodes).toHaveLength(2)
    expect(nodes[0]?.text()).toContain('Internal orchestrator')
    expect(nodes[1]?.text()).toContain('Local task')
  })

  it('updates a Map run node when a lifecycle event arrives', async () => {
    const run = agentRun({ state: 'queued' })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [run], nextCursor: null })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    const node = wrapper.get(`[data-node-id="run:${run.runId}"]`)
    expect(node.attributes('data-state')).toBe('queued')
    const subscriptions = mocks.subscribeAgentRuns.mock.calls
    expect(subscriptions.length).toBeGreaterThan(0)
    const receive = subscriptions[0]?.[2] as (event: ReturnType<typeof agentEvent>) => void
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun({ state: 'running', revision: run.revision + 1 }),
      worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null,
    })
    mocks.getAgentRun.mockResolvedValue(agentRun({ state: 'running', revision: run.revision + 1 }))
    receive(agentEvent({ runId: run.runId, state: 'running', revision: run.revision + 1, sequence: 1 }))
    await flushPromises()
    expect(wrapper.get(`[data-node-id="run:${run.runId}"]`).attributes('data-state')).toBe('running')
  })

  it('groups a linked run under its flow execution and target on the map', async () => {
    const run = agentRun()
    flowMocks.getFlowExecutionForRun.mockResolvedValue({
      id: 'execution-1', flowId: 'implement-review-deliver', state: 'waiting_review',
      definition: { name: 'Implement, review & deliver' },
      package: { targetBranch: 'main' },
      nodes: [{ agentRunIds: [run.runId] }],
    })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    await flushPromises()
    expect(flowMocks.getFlowExecutionForRun).toHaveBeenCalledWith(run.runId, AGENT_TEST_REPOSITORY)
    expect(wrapper.findAll('[data-flow-execution]')).toHaveLength(1)
    expect(wrapper.get('[data-flow-execution="execution-1"]').text()).toContain('Implement, review & deliver')
    expect(wrapper.get('.agents-map-node.target').text()).toContain('main')
    await wrapper.get('[data-flow-execution="execution-1"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.tab.flows"]').attributes('aria-selected')).toBe('true')
  })

  it('keeps Map selected while inspecting another run until Open in Workbench', async () => {
    const first = agentRun({ runId: '00000000000000000000000000000001', createdAtMs: 200 })
    const second = agentRun({ runId: '00000000000000000000000000000002', createdAtMs: 100, displayName: 'Second run' })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [first, second], nextCursor: null })
    mocks.getAgentRunDetail.mockImplementation(async (runId: string) => ({
      run: runId === first.runId ? first : second, worktreeAvailability: 'none',
      steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null,
    }))
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    await wrapper.get(`[data-node-id="run:${second.runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.map"]').isVisible()).toBe(true)
    expect(wrapper.get('.agents-map-inspector').text()).toContain('Second run')
    expect(wrapper.get('[data-ui="agent-workspace.tab.map"]').attributes('aria-selected')).toBe('true')
    await wrapper.get('.agents-map-inspector button').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.tab.workbench"]').attributes('aria-selected')).toBe('true')
  })

  it('opens a flow run in Workbench', async () => {
    const first = agentRun({ runId: '00000000000000000000000000000001', createdAtMs: 200 })
    const second = agentRun({ runId: '00000000000000000000000000000002', createdAtMs: 100 })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [first, second], nextCursor: null })
    mocks.getAgentRunDetail.mockImplementation(async (runId: string) => ({
      run: runId === first.runId ? first : second, worktreeAvailability: 'none',
      steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null,
    }))
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    await wrapper.findAll('.agents-flow-list button')[1]?.trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.tab.workbench"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('.agents-detail-title').text()).toContain(second.runId)
  })

  it('keeps repository Map, Metrics and Flows visible while selected history loads or is unavailable', async () => {
    const first = agentRun({ createdAtMs: 200 })
    const second = agentRun({ runId: '00000000000000000000000000000002', createdAtMs: 100 })
    let rejectSecond: ((reason: unknown) => void) | undefined
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [first, second], nextCursor: null })
    mocks.getAgentRunDetail.mockImplementation((runId: string) => runId === first.runId
      ? Promise.resolve({ run: first, worktreeAvailability: 'none', steps: [], artifacts: [],
        nextStepSequence: null, nextArtifactId: null })
      : new Promise((_resolve, reject) => { rejectSecond = reject }))
    const { wrapper, pinia } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    await wrapper.get(`[data-node-id="run:${second.runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-ui="agent-workspace.map.nodes"] .agents-map-node').length).toBeGreaterThan(0)
    expect(wrapper.find(`[data-node-id="run:${first.runId}"]`).exists()).toBe(true)
    expect(wrapper.find(`[data-node-id="run:${second.runId}"]`).exists()).toBe(true)
    expect(wrapper.get('.agents-map-inspector').text()).not.toContain(AGENT_WORKSPACE_COPY.loading)
    await wrapper.get('[data-ui="agent-workspace.tab.workbench"]').trigger('click')
    await wrapper.get('[data-ui="agent-workspace.detail.events"]').trigger('click')
    const historyJobs = useBackgroundTasksStore(pinia).tasks.filter(task => task.subject === AGENT_RUN_COPY.historyLoading)
    expect(historyJobs.length).toBeGreaterThan(0)
    expect(historyJobs).toHaveLength(1)
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    expect(wrapper.get('.agents-stats').text()).toContain('2')
    const inspector = wrapper.get('[data-ui="agent-workspace.metrics.inspector"]')
    expect(inspector.text()).not.toContain(AGENT_WORKSPACE_COPY.loading)
    expect(inspector.find('[data-ui="empty-state"]').exists()).toBe(false)
    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    expect(wrapper.get('.agents-flow-list').text()).toContain(first.runId)
    expect(wrapper.get('.agents-flow-list').text()).toContain(second.runId)
    expect(wrapper.get('[data-ui="agent-workspace.flows.state"]').text()).toBe('loading')

    expect(rejectSecond).toBeDefined()
    rejectSecond?.({ ipcError: { code: 'agent_run_not_found' } })
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    expect(wrapper.findAll('[data-ui="agent-workspace.map.nodes"] .agents-map-node').length).toBeGreaterThan(0)
    expect(wrapper.find(`[data-node-id="run:${first.runId}"]`).exists()).toBe(true)
    expect(wrapper.get('.agents-map-inspector').text()).not.toContain(AGENT_WORKSPACE_COPY.unavailable)
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    expect(wrapper.get('.agents-stats').text()).toContain('2')
    expect(wrapper.get('[data-ui="agent-workspace.metrics.inspector"]').text()).not.toContain(AGENT_WORKSPACE_COPY.unavailable)
    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    expect(wrapper.get('.agents-flow-list').text()).toContain(first.runId)
    expect(wrapper.get('[data-ui="agent-workspace.flows.state"]').text()).toBe('unavailable')
  })

  it('labels run ticket linkage as unavailable without typed linkage data', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('.agents-ticket').text()).toBe('')
  })

  it('opens the selected run execution path and receipts in Flows', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun(), worktreeAvailability: 'none',
      steps: [{ runId: agentRun().runId, sequence: 1, eventSequence: 1, attempt: 1, revision: 1,
        runState: 'running', kind: 'admission', state: 'succeeded', startedAtMs: 100, finishedAtMs: 150, failure: null }],
      artifacts: [{ id: 'a'.repeat(32), runId: agentRun().runId, stepSequence: 1,
        kind: 'snapshot', sha256Hex: 'b'.repeat(64), sizeBytes: 12, createdAtMs: 150, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.view-flow"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.tab.flows"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('[data-ui="agent-workspace.flows"]').text()).toContain('Flow library')
    expect(wrapper.get('[data-ui="agent-workspace.flows.steps"]').text()).toContain('admission')
    expect(wrapper.get('[data-ui="agent-workspace.flows.steps"]').text()).toContain('snapshot')
    const subscriptionFailure = mocks.subscribeAgentRuns.mock.calls[0][4] as (error: Error) => void
    subscriptionFailure(new Error('subscription failed'))
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.flows.state"]').text()).toBe('unavailable')
    expect(wrapper.find('[data-ui="agent-workspace.flows.steps"]').exists()).toBe(false)
  })

  it('keeps a worktree admission failure in the run detail', async () => {
    const run = agentRun({ worktreePath: '/work/agent', worktreeId: '00000000000000000000000000000002' })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [run], nextCursor: null })
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run, worktreeAvailability: 'available', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null })
    commands.getWorktreeState.mockResolvedValueOnce({ status: 'error', error: { code: 'worktree', message: 'Missing' } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-workspace.user-layer-disclaimer"]').exists()).toBe(false)
    await wrapper.get('[data-ui="agent-workspace.open-worktree"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.agents-detail [role="alert"]').exists()).toBe(false)
  })

  it('enables Open Worktree after a same-state worktree creation event', async () => {
    const preparing = agentRun({ state: 'preparing' })
    const created = agentRun({ state: 'preparing', revision: preparing.revision + 1,
      worktreePath: '/work/agent', worktreeId: '00000000000000000000000000000002' })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [preparing], nextCursor: null })
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: preparing, worktreeAvailability: 'none',
      steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
      .mockResolvedValue({ run: created, worktreeAvailability: 'available',
        steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
    mocks.getAgentRun.mockResolvedValue(created)
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.open-worktree"]').attributes('disabled')).toBeDefined()
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ state: 'preparing', revision: created.revision, sequence: 1 }))
    await flushPromises()
    const openWorktree = wrapper.get('[data-ui="agent-workspace.open-worktree"]')
    expect(openWorktree.attributes('disabled')).toBeUndefined()
    expect(openWorktree.text()).toBe(AGENT_WORKBENCH_COPY.openWorktree)
  })

  it('shows the recorded attached layer after the active selection changes', async () => {
    const recorded = { name: 'old-tools', sha256: 'a'.repeat(64) }
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun(), userLayer: recorded, worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
    })
    const { wrapper } = mountView()
    await flushPromises()
    const label = wrapper.get('[data-ui="agent-workspace.user-layer-disclaimer"]').text()
    expect(label).toContain(AGENT_WORKBENCH_COPY.userLayerAttached(recorded.name, recorded.sha256))
    expect(label).toContain(AGENT_WORKBENCH_COPY.userLayerDisclaimer)
  })

  it('shows a base revision refusal in failed agent run details', async () => {
    const run = agentRun({ state: 'failed', failure: 'userLayerBaseIncompatible' as AgentRun['failure'] })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [run], nextCursor: null })
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run, userLayer: null, worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace.user-layer-incompatible"]').text()).toContain('another base image revision')
  })

  it('drops a pending worktree admission failure after selecting another run', async () => {
    const first = agentRun({ worktreePath: '/work/agent', worktreeId: '00000000000000000000000000000002', createdAtMs: 2 })
    const second = agentRun({ runId: '00000000000000000000000000000003', createdAtMs: 1 })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [first, second], nextCursor: null })
    mocks.getAgentRunDetail.mockImplementation(async (runId: string) => ({
      run: runId === first.runId ? first : second, worktreeAvailability: 'available',
      steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null,
    }))
    let rejectAdmission: (() => void) | undefined
    commands.getWorktreeState.mockImplementationOnce(() => new Promise(resolve => {
      rejectAdmission = () => resolve({ status: 'error', error: { code: 'worktree', message: 'Missing' } })
    }))
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.open-worktree"]').trigger('click')
    await wrapper.get(`[data-ui="agent-workspace.run.${second.runId}"]`).trigger('click')
    await flushPromises()
    rejectAdmission?.()
    await flushPromises()
    expect(wrapper.get('.agents-detail-title').text()).toContain(second.runId)
    expect(wrapper.find('.agents-detail [role="alert"]').exists()).toBe(false)
  })

  it('drops a pending worktree admission failure after the repository changes with the same run selected', async () => {
    const run = agentRun({ worktreePath: '/work/agent', worktreeId: '00000000000000000000000000000002' })
    mocks.listAgentRuns.mockResolvedValue({ rows: [run], nextCursor: null })
    mocks.getAgentRunDetail.mockResolvedValue({ run, worktreeAvailability: 'available', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null })
    let rejectAdmission: (() => void) | undefined
    commands.getWorktreeState.mockImplementationOnce(() => new Promise(resolve => {
      rejectAdmission = () => resolve({ status: 'error', error: { code: 'worktree', message: 'Missing' } })
    }))
    const { wrapper, repository } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.open-worktree"]').trigger('click')
    repository.repoPath = OTHER_REPOSITORY
    await flushPromises()
    expect(wrapper.get('.agents-detail-title').text()).toContain(run.runId)
    rejectAdmission?.()
    await flushPromises()
    expect(wrapper.find('.agents-detail [role="alert"]').exists()).toBe(false)
    expect(commands.getWorktreeState).toHaveBeenCalledWith(AGENT_TEST_REPOSITORY, run.worktreePath)
  })

  it('publishes a completed author result through the shared command and opens review', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    const record = { id: 'local-run', title: 'Agent change' }
    commands.publishAgentAuthor.mockResolvedValue({ status: 'ok', data: { kind: 'Published', data: { record } } })
    const { wrapper, pinia } = mountView()
    const open = vi.spyOn(useWorkspaceStore(pinia), 'openLocalReviewTab').mockReturnValue('local-tab')
    const load = vi.spyOn(useLocalPullRequestsStore(pinia), 'load').mockResolvedValue(true)
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(commands.publishAgentAuthor).toHaveBeenCalledWith(agentRun().runId, AGENT_TEST_REPOSITORY)
    expect(load).toHaveBeenCalledWith(AGENT_TEST_REPOSITORY)
    expect(open).toHaveBeenCalledWith({ repoPath: AGENT_TEST_REPOSITORY, localPullRequestId: record.id }, record.title)
    expect(wrapper.text()).toContain(AGENT_RUN_COPY.publishSucceeded)
  })

  it('reports a revision conflict returned by the shared publish command', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    commands.publishAgentAuthor.mockResolvedValue({ status: 'ok', data: { kind: 'Refused', data: { reason: 'Changed' } } })
    const { wrapper, pinia } = mountView()
    const open = vi.spyOn(useWorkspaceStore(pinia), 'openLocalReviewTab')
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(open).not.toHaveBeenCalled()
    expect(useMessagesStore().items.some(item => item.text === AGENT_RUN_COPY.publishFailed)).toBe(true)
  })

  it('offers a repair after the pull request publishes without its projection', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    commands.publishAgentAuthor.mockResolvedValue({ status: 'ok', data: { kind: 'ProjectionPending', data: {
      record: { id: 'local-run', title: 'Agent change' },
      failure: { operation: 'store_upsert_local_pull_request_projection', table: 'local_pull_request_projection', detail: 'unavailable' },
    } } })
    const { wrapper, pinia } = mountView()
    const open = vi.spyOn(useWorkspaceStore(pinia), 'openLocalReviewTab')
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(open).not.toHaveBeenCalled()
    expect(useMessagesStore().items.some(item => item.text === AGENT_RUN_COPY.publishProjectionPending)).toBe(true)
  })

  it('renders an unavailable Author result without opening review', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    commands.publishAgentAuthor.mockResolvedValue({ status: 'ok', data: { kind: 'Unavailable', data: { reason: 'WorktreeMissing' } } })
    const { wrapper, pinia } = mountView()
    const open = vi.spyOn(useWorkspaceStore(pinia), 'openLocalReviewTab')
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(open).not.toHaveBeenCalled()
    expect(useMessagesStore().items.some(item => item.text === AGENT_RUN_COPY.publishUnavailable)).toBe(true)
  })

  it('does not open an Author review after its repository disappears during refresh', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    commands.publishAgentAuthor.mockResolvedValue({ status: 'ok', data: { kind: 'Published', data: {
      record: { id: 'local-run', title: 'Agent change' },
    } } })
    const { wrapper, repository, pinia } = mountView()
    const open = vi.spyOn(useWorkspaceStore(pinia), 'openLocalReviewTab')
    let finishLoad: ((value: boolean) => void) | undefined
    const load = vi.spyOn(useLocalPullRequestsStore(pinia), 'load').mockImplementation(() => new Promise(resolve => {
      finishLoad = resolve
    }))
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(load).toHaveBeenCalledWith(AGENT_TEST_REPOSITORY)
    repository.repoPath = null
    await flushPromises()
    expect(finishLoad).toBeDefined()
    finishLoad?.(true)
    await flushPromises()
    expect(open).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="agent-runs.unavailable"]').exists()).toBe(true)
  })

  it('shows an idle subscription agent waiting for inbox with a manual check action', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ state: 'idle' as AgentRun['state'] })], nextCursor: null })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-group="idle"]').text()).toContain(AGENT_RUN_COPY.groups.idle)
    expect(wrapper.get('[data-run-id] button:first-child').text()).toBe(AGENT_RUN_COPY.checkInbox)
    expect(wrapper.get('[data-run-id] button:last-child').text()).toBe(AGENT_RUN_COPY.cancel)
    await wrapper.get('[data-run-id] button:first-child').trigger('click')
    await flushPromises()
    expect(mocks.resumeAgentRun).toHaveBeenCalledWith(agentRun().runId, 4)
  })

  it('shows the typed unavailable reason for a missing CLI session', async () => {
    const failure = 'sessionUnavailable' as AgentRun['failure']
    const { wrapper, pinia } = await publishLiveFailure(failure)
    expect(wrapper.find('[data-ui="agent-runs.unavailable-reason"]').exists()).toBe(false)
    expect(useMessagesStore(pinia).items.filter(item => item.failure?.kind === 'agent-run')).toMatchObject([{
      severity: 'error', failure: { kind: 'agent-run', code: failure },
      text: AGENT_RUN_COPY.failureText(AGENT_RUN_FAILURE_STAGES.session, AGENT_RUN_COPY.sessionUnavailable),
    }])
  })

  it('reports inbox delivery failure in the message centre', async () => {
    const failure = 'inboxDeliveryFailed' as AgentRun['failure']
    const { pinia } = await publishLiveFailure(failure)
    expect(useMessagesStore(pinia).items.filter(item => item.failure?.kind === 'agent-run')).toMatchObject([{
      severity: 'error', failure: { kind: 'agent-run', code: failure },
      text: AGENT_RUN_COPY.failureText(AGENT_RUN_FAILURE_STAGES.running, AGENT_RUN_COPY.inboxDeliveryFailed),
    }])
  })

  it('reports malformed inbox frames separately in the message centre', async () => {
    const failure = 'inboxProtocolRejected' as AgentRun['failure']
    const { pinia } = await publishLiveFailure(failure)
    expect(useMessagesStore(pinia).items.filter(item => item.failure?.kind === 'agent-run')).toMatchObject([{
      severity: 'error', failure: { kind: 'agent-run', code: failure },
      text: AGENT_RUN_COPY.failureText(AGENT_RUN_FAILURE_STAGES.running, AGENT_RUN_COPY.inboxProtocolRejected),
    }])
  })

  it('shows the durable account wait and reset time with cancel available', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({
      rows: [agentRun({ state: 'waitingForAccount', waitingResetAtMs: WAITING_RESET_AT_MS })], nextCursor: null,
    })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-group="waiting"]').text()).toContain(AGENT_RUN_COPY.groups.waiting)
    expect(wrapper.get('[data-ui="agent-runs.waiting-reset"]').text()).toContain(new Date(WAITING_RESET_AT_MS).toLocaleString())
    expect(wrapper.get('[data-run-id] button').text()).toBe(AGENT_RUN_COPY.cancel)
  })

  it('passes the current revision to pause, resume and cancel IPC actions', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.findAll('[data-run-id]')).toHaveLength(1)
    await wrapper.get('[data-run-id] button:first-child').trigger('click')
    await flushPromises()
    expect(mocks.pauseAgentRun).toHaveBeenCalledWith(agentRun().runId, 4)
    await wrapper.get('[data-run-id] button:first-child').trigger('click')
    await flushPromises()
    expect(mocks.resumeAgentRun).toHaveBeenCalledWith(agentRun().runId, 5)
    await wrapper.get('[data-run-id] button:last-child').trigger('click')
    await flushPromises()
    expect(mocks.cancelAgentRun).toHaveBeenCalledWith(agentRun().runId, 6)
  })

  it('renders a typed unavailable state for a missing repository', async () => {
    const { wrapper } = mountView(null)
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).not.toContain(AGENT_RUN_COPY.unavailable)
    expect(wrapper.get('[data-ui="agent-tooling.prompt"]').text()).toBe(AGENT_WORKBENCH_COPY.selectRun)
    expect(wrapper.find('[data-ui="agent-workspace.console.lines"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.counts"]').text()).toBe('')
    expect(wrapper.get('[data-ui="agent-bus.unavailable"]').text()).toBe('')
    await wrapper.get('[data-ui="agent-workspace.new-task"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-author.form"]').text()).not.toContain(AGENT_RUN_COPY.authorUnavailable)
    expect(mocks.listAgentRuns).not.toHaveBeenCalled()
  })

  it('renders the backend repository-unavailable outcome without loading runs', async () => {
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'repositoryUnavailable', value: { repositoryPath: AGENT_TEST_REPOSITORY } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).not.toContain(AGENT_RUN_COPY.unavailable)
    expect(mocks.listAgentRuns).not.toHaveBeenCalled()
  })

  it('renders the empty state when the run list is empty', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [], nextCursor: null })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.empty"]').text()).toContain(AGENT_RUN_COPY.empty)
    expect(wrapper.get('[data-ui="agent-runs.empty"]').classes()).toContain('gc-empty-state--stage')
    expect(wrapper.get('[data-ui="agent-runs.new-task"]').classes()).toContain('h-gc-34')
    await wrapper.get('[data-ui="agent-runs.new-task"]').trigger('click')
    expect(wrapper.find('[data-ui="agent-author.form"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-run-id]')).toHaveLength(0)
  })

  it('shows unavailable worktree ownership without losing the run list', async () => {
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'available', value: { rows: [{
      worktree: { path: '/work/missing', branchName: null, headOid: null, locked: false, lockReason: null, prunable: false },
      owner: null, availability: 'unavailable',
    }] } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.findAll('[data-run-id]')).toHaveLength(1)
    expect(wrapper.get('[data-ui="agent-runs.worktrees"]').text()).not.toContain(AGENT_RUN_COPY.worktreeUnavailable)
  })

  it('opens the exact owned run from the worktree chip', async () => {
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'available', value: { rows: [{
      worktree: { path: '/work/agent', branchName: null, headOid: null, locked: false, lockReason: null, prunable: false },
      owner: { repositoryId: AGENT_TEST_REPOSITORY, worktreeId: '00000000000000000000000000000002',
        worktreePath: '/work/agent', runId: agentRun().runId, state: 'running' },
      availability: 'available',
    }] } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-runs.owner.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(mocks.getAgentRunDetail).toHaveBeenCalledWith(agentRun().runId, null, null)
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain(agentRun().runId)
  })

  it('owned_run_opens_map_metrics_and_flows_with_return_context', async () => {
    const owned = agentRun({ state: 'running', disposition: 'active', worktreeId: '00000000000000000000000000000002',
      worktreePath: '/work/agent', createdAtMs: 100, updatedAtMs: 300 })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [owned], nextCursor: null })
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'available', value: { rows: [{
      worktree: { path: '/work/agent', branchName: null, headOid: null, locked: false, lockReason: null, prunable: false },
      owner: { repositoryId: AGENT_TEST_REPOSITORY, worktreeId: owned.worktreeId,
        worktreePath: '/work/agent', runId: owned.runId, state: 'running' },
      availability: 'available',
    }] } })
    mocks.getAgentRunDetail.mockResolvedValue({
      run: owned, worktreeAvailability: 'available',
      steps: [
        { runId: owned.runId, sequence: 1, eventSequence: 1, attempt: 1, revision: 1,
          runState: 'running', kind: 'admission', state: 'succeeded', startedAtMs: 100, finishedAtMs: 150, failure: null },
        { runId: owned.runId, sequence: 2, eventSequence: 2, attempt: 1, revision: 2,
          runState: 'running', kind: 'execution', state: 'succeeded', startedAtMs: 150, finishedAtMs: 300, failure: null },
      ],
      artifacts: [{ id: 'a'.repeat(32), runId: owned.runId, stepSequence: 2,
        kind: 'log', sha256Hex: 'b'.repeat(64), sizeBytes: 32, createdAtMs: 300, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null,
    })
    const receipt = {
      message: { seq: 1, id: 'message', threadId: 'thread', sender: 'human', provenance: 'human',
        kind: 'note', body: 'Done', sentAtMs: 300 },
      delivery: null,
      receipts: [{ id: 'delivery', recipient: 'agent-principal', state: 'acked', ackedAtMs: 310, refusalReason: null }],
    }
    busMocks.listBusInbox.mockResolvedValueOnce({ rows: [receipt], nextSeq: 1, hasMore: false })
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    workspace.openRepositoryTab(AGENT_TEST_REPOSITORY)
    useRepositoryStore(pinia).repoPath = AGENT_TEST_REPOSITORY
    const shell = useShellStore(pinia)
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    const returnSurface = shell.repositorySurface
    shell.openAgentRun(owned.runId)
    const wrapper = mount(GcAgentsView, { props: { busPrincipalId: 'human' }, global: { plugins: [pinia] } })
    await flushPromises()
    expect(mocks.getAgentRunDetail).toHaveBeenCalledWith(owned.runId, null, null)
    expect(wrapper.get('[data-ui="agent-workspace.workbench"]').text()).toContain(owned.runId)
    expect(wrapper.get('[data-ui="agent-workspace"]').element.previousElementSibling?.tagName).toBe('H1')
    expect(wrapper.get(`[data-ui="agent-runs.owner.${owned.runId}"]`).text()).toBe(owned.runId)

    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.map.nodes"]').text()).toContain(owned.runId.slice(0, 8))
    expect(wrapper.get('[data-ui="agent-workspace.map.nodes"]').text()).not.toContain('/work/agent')
    expect(wrapper.get('.agents-map-inspector').text()).toContain('/work/agent')
    expect(wrapper.get('.agents-map-inspector').text()).toContain('execution')

    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    const metrics = wrapper.get('[data-ui="agent-workspace.metrics.values"]').text()
    expect(metrics).toContain(`${AGENT_WORKSPACE_COPY.stepCount}2`)
    expect(metrics).toContain(`${AGENT_WORKSPACE_COPY.artifactBytes}32`)
    expect(metrics).toContain(`${AGENT_WORKSPACE_COPY.recordedSpan}200 ${AGENT_WORKSPACE_COPY.milliseconds}`)

    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.flows"]').text()).toContain('Flow library')

    await wrapper.get('[data-ui="agent-workspace.return"]').trigger('click')
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe(returnSurface)
  })

  it.each(['pullRequests', 'review'] as const)('returns to the saved repository surface from %s', async origin => {
    const pinia = createPinia()
    useWorkspaceStore(pinia).openRepositoryTab(AGENT_TEST_REPOSITORY)
    useRepositoryStore(pinia).repoPath = AGENT_TEST_REPOSITORY
    const shell = useShellStore(pinia)
    shell.navigate({ view: 'repository', surface: 'rebase' })
    shell.navigate({ view: origin, surface: shell.repositorySurface })
    shell.openAgentRun(agentRun().runId)
    const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
    await flushPromises()

    expect(shell.canGoBack).toBe(true)
    expect(shell.past[shell.past.length - 1]?.view).toBe(origin)
    expect(wrapper.get('[data-ui="agent-workspace.return"]').text()).toBe(AGENT_WORKSPACE_COPY.returnToRepository)
    await wrapper.get('[data-ui="agent-workspace.return"]').trigger('click')
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('rebase')
  })

  it('returns to the repository tab and its surface from a local review tab', async () => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const originTabId = workspace.openRepositoryTab(AGENT_TEST_REPOSITORY)
    repository.repoPath = AGENT_TEST_REPOSITORY
    shell.navigate({ view: 'repository', surface: 'rebase' })
    const otherTabId = workspace.openRepositoryTab(OTHER_REPOSITORY)
    repository.repoPath = OTHER_REPOSITORY
    shell.navigate({ view: 'repository', surface: 'conflicts' })
    const reviewTabId = workspace.openLocalReviewTab({ repoPath: AGENT_TEST_REPOSITORY, localPullRequestId: LOCAL_REVIEW_ID }, 'Review one')
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
    shell.openAgentRun(agentRun().runId)
    const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
    await flushPromises()

    expect(workspace.activeTabId).toBe(reviewTabId)
    expect(repository.activeTabId).toBe(otherTabId)
    await wrapper.get('[data-ui="agent-workspace.return"]').trigger('click')
    expect(workspace.activeTabId).toBe(originTabId)
    expect(repository.activeTabId).toBe(originTabId)
    expect(repository.repoPath).toBe(AGENT_TEST_REPOSITORY)
    expect(shell.activeTabId).toBe(originTabId)
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('rebase')
  })

  it('returns to the saved repository tab from a provider review tab', async () => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const originTabId = workspace.openRepositoryTab(AGENT_TEST_REPOSITORY)
    repository.repoPath = AGENT_TEST_REPOSITORY
    shell.navigate({ view: 'repository', surface: 'rebase' })
    const reviewTabId = workspace.openReviewTab({ connectionId: 'account', remoteId: 'remote', fullPath: 'group/repository', number: PROVIDER_REVIEW_NUMBER }, 'Review one')
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
    shell.openAgentRun(agentRun().runId)
    const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
    await flushPromises()

    expect(workspace.activeTabId).toBe(reviewTabId)
    await wrapper.get('[data-ui="agent-workspace.return"]').trigger('click')
    expect(workspace.activeTabId).toBe(originTabId)
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('rebase')
  })

  it.each(['closed', 'unavailable'] as const)('shows an unavailable return target when the originating tab is %s', async state => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const originTabId = workspace.openRepositoryTab(AGENT_TEST_REPOSITORY)
    repository.repoPath = AGENT_TEST_REPOSITORY
    shell.navigate({ view: 'repository', surface: 'rebase' })
    const reviewTabId = workspace.openLocalReviewTab({ repoPath: AGENT_TEST_REPOSITORY, localPullRequestId: LOCAL_REVIEW_ID }, 'Review one')
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
    shell.openAgentRun(agentRun().runId)
    const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
    await flushPromises()

    if (state === 'closed') workspace.closeTab(originTabId)
    else workspace.setTabAvailability(originTabId, false)
    await flushPromises()

    expect(workspace.activeTabId).toBe(reviewTabId)
    expect(wrapper.find('[data-ui="agent-workspace.return-unavailable"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace"]').text()).not.toContain(AGENT_WORKSPACE_COPY.repositoryUnavailable(AGENT_TEST_REPOSITORY))
    expect(useMessagesStore(pinia).items.some(item => item.text === AGENT_WORKSPACE_COPY.repositoryUnavailable(AGENT_TEST_REPOSITORY))).toBe(true)
    expect(wrapper.get('[data-ui="agent-workspace.return"]').text()).toBe(AGENT_WORKSPACE_COPY.returnToPullRequests)
    await wrapper.get('[data-ui="agent-workspace.return"]').trigger('click')
    expect(shell.activeView).toBe('pullRequests')
    expect(workspace.activeTabId).toBe(reviewTabId)
  })

  it.each([
    ['loadState', 'repository_not_in_session'],
    ['refreshState', 'repository_path_unavailable'],
  ] as const)('shows an unavailable return target when the originating tab has a %s failure after mount', async (failureState, code) => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const originTabId = workspace.openRepositoryTab(AGENT_TEST_REPOSITORY)
    repository.repoPath = AGENT_TEST_REPOSITORY
    repository.loadState = 'ready'
    shell.navigate({ view: 'repository', surface: 'rebase' })
    workspace.openRepositoryTab(OTHER_REPOSITORY)
    repository.repoPath = OTHER_REPOSITORY
    const reviewTabId = workspace.openLocalReviewTab({ repoPath: AGENT_TEST_REPOSITORY, localPullRequestId: LOCAL_REVIEW_ID }, 'Review one')
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
    shell.openAgentRun(agentRun().runId)
    const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
    await flushPromises()

    expect(wrapper.get('[data-ui="agent-workspace.return"]').text()).toBe(AGENT_WORKSPACE_COPY.returnToRepository)
    const originState = repository.resolveTab(originTabId)!.state
    originState[failureState] = 'error'
    if (failureState === 'loadState') originState.error = { code, message: AGENT_WORKSPACE_COPY.repositoryUnavailable(AGENT_TEST_REPOSITORY) }
    else originState.refreshError = { code, message: AGENT_WORKSPACE_COPY.repositoryUnavailable(AGENT_TEST_REPOSITORY) }
    await flushPromises()

    expect(workspace.tabFor(originTabId)?.available).toBe(true)
    expect(originState.repoPath).toBe(AGENT_TEST_REPOSITORY)
    expect(wrapper.find('[data-ui="agent-workspace.return-unavailable"]').exists()).toBe(false)
    expect(useMessagesStore(pinia).items.some(item => item.text === AGENT_WORKSPACE_COPY.repositoryUnavailable(AGENT_TEST_REPOSITORY))).toBe(true)
    expect(wrapper.get('[data-ui="agent-workspace.return"]').text()).toBe(AGENT_WORKSPACE_COPY.returnToPullRequests)
    await wrapper.get('[data-ui="agent-workspace.return"]').trigger('click')
    expect(shell.activeView).toBe('pullRequests')
    expect(workspace.activeTabId).toBe(reviewTabId)
  })

  it('returns to the repository after a recoverable refresh error on the originating tab', async () => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const originTabId = workspace.openRepositoryTab(AGENT_TEST_REPOSITORY)
    repository.repoPath = AGENT_TEST_REPOSITORY
    repository.loadState = 'ready'
    shell.navigate({ view: 'repository', surface: 'rebase' })
    workspace.openRepositoryTab(OTHER_REPOSITORY)
    repository.repoPath = OTHER_REPOSITORY
    workspace.openLocalReviewTab({ repoPath: AGENT_TEST_REPOSITORY, localPullRequestId: LOCAL_REVIEW_ID }, 'Review one')
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
    shell.openAgentRun(agentRun().runId)
    const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
    await flushPromises()

    expect(wrapper.get('[data-ui="agent-workspace.return"]').text()).toBe(AGENT_WORKSPACE_COPY.returnToRepository)
    const originState = repository.resolveTab(originTabId)!.state
    originState.refreshState = 'error'
    originState.refreshError = { code: 'validation', message: REFRESH_COPY.invalid }
    await flushPromises()

    expect(wrapper.find('[data-ui="agent-workspace.return-unavailable"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.return"]').text()).toBe(AGENT_WORKSPACE_COPY.returnToRepository)
    await wrapper.get('[data-ui="agent-workspace.return"]').trigger('click')
    expect(workspace.activeTabId).toBe(originTabId)
    expect(repository.repoPath).toBe(AGENT_TEST_REPOSITORY)
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('rebase')
  })

  it('makes a selected run unavailable when the repository disappears and returns home', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    useWorkspaceStore(pinia).openRepositoryTab(AGENT_TEST_REPOSITORY)
    repository.repoPath = AGENT_TEST_REPOSITORY
    const shell = useShellStore(pinia)
    shell.navigate({ view: 'repository', surface: 'rebase' })
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
    shell.openAgentRun(agentRun().runId)
    const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain(agentRun().runId)

    repository.repoPath = null
    await flushPromises()

    expect(shell.canGoBack).toBe(true)
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).not.toContain(AGENT_RUN_COPY.unavailable)
    expect(wrapper.get('[data-ui="agent-workspace"]').text()).toContain(agentRun().runId)
    expect(wrapper.find('[data-ui="agent-tooling.panel"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.run-unavailable"]').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    expect(wrapper.find('[data-ui="agent-history.ready"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="agent-workspace.workbench"]').exists()).toBe(true)
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.map"]').text()).not.toContain(AGENT_RUN_COPY.unavailable)
    await wrapper.get('[data-ui="agent-workspace.tab.metrics"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.metrics.inspector"]').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    await wrapper.get('[data-ui="agent-workspace.tab.flows"]').trigger('click')
    expect(wrapper.get('[data-ui="agent-workspace.flows"]').text()).toContain('Flow library')
    expect(wrapper.find('[data-ui="agent-workspace.return-unavailable"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-workspace.return"]').text()).toBe(AGENT_WORKSPACE_COPY.returnToPullRequests)
    await wrapper.get('[data-ui="agent-workspace.return"]').trigger('click')
    expect(shell.activeView).toBe('pullRequests')
  })

  it('escapes bidi controls in a mapped repository worktree path', async () => {
    const worktreePath = '/work/\u202eagent'
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ worktreePath })], nextCursor: null })
    mocks.getAgentRunDetail.mockResolvedValueOnce({ run: agentRun({ worktreePath }), worktreeAvailability: 'available',
      steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'available', value: { rows: [{
      worktree: { path: worktreePath, branchName: null, headOid: null, locked: false, lockReason: null, prunable: false },
      owner: null, availability: 'available',
    }] } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get('[data-ui="agent-workspace.tab.map"]').trigger('click')
    await wrapper.get(`[data-node-id="run:${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    const inspector = wrapper.get('.agents-map-inspector').text()
    expect(inspector.length).toBeGreaterThan(0)
    expect(inspector).toContain('\\u202Eagent')
    expect(inspector).not.toContain(worktreePath)
    expect(wrapper.get('[data-ui="agent-workspace.map.nodes"]').text()).not.toContain(worktreePath)
  })

  it('marks a newly targeted unlisted run unavailable while the Agents view stays mounted', async () => {
    const otherId = '00000000000000000000000000000003'
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun({ runId: otherId }), worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
    })
    const { wrapper, pinia } = mountView()
    await flushPromises()
    useShellStore(pinia).openAgentRun(otherId)
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-workspace"]').text()).toContain(otherId)
    expect(wrapper.get('[data-ui="agent-workspace.run-unavailable"]').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    expect(mocks.getAgentRunDetail).not.toHaveBeenCalledWith(otherId, null, null)
    expect(useShellStore(pinia).agentRunTarget).toBeNull()
  })

  it('marks a deep-linked run unavailable when the repository is unavailable', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun({ disposition: 'removed' }), worktreeAvailability: 'removed', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
    })
    const { wrapper } = mountView(null, agentRun().runId)
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-runs.unavailable"]').exists()).toBe(true)
    expect(mocks.getAgentRunDetail).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="agent-workspace.run-unavailable"]').text()).not.toContain(AGENT_WORKSPACE_COPY.selectedRunUnavailable)
    expect(wrapper.get('[data-ui="agent-workspace.view-flow"]').attributes('disabled')).toBeDefined()
  })

  it('keeps a linked author run history open while showing publication controls', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    const { wrapper } = mountView(AGENT_TEST_REPOSITORY, agentRun().runId)
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain(agentRun().runId)
    expect(wrapper.find(`[data-ui="agent-author.publish.${agentRun().runId}"]`).exists()).toBe(true)
  })
})
