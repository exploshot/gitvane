import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest'

import GcAgentsView from '@/components/views/GcAgentsView.vue'
import { AgentBusApiError } from '@/api/agentBus'
import { AGENT_BUS_COPY } from '@/constants/agentBus'
import { AGENT_RUN_COPY } from '@/constants/agentRuns'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useAgentRunsStore } from '@/stores/agentRuns'
import type { AgentRun } from '@/types/generated/bindings'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { AGENT_TEST_REPOSITORY, agentEvent, agentOwners, agentReplay, agentRun } from '@/tests/support/agentRunFixtures'

const WAITING_RESET_AT_MS = Date.UTC(2026, 9, 7, 12)

const mocks = vi.hoisted(() => ({
  listAgentRuns: vi.fn(), getAgentRun: vi.fn(), getAgentRunReplay: vi.fn(),
  getAgentRunDetail: vi.fn(), readAgentArtifactChunk: vi.fn(),
  listAgentWorktreeOwners: vi.fn(), subscribeAgentRuns: vi.fn(),
  pauseAgentRun: vi.fn(), resumeAgentRun: vi.fn(), cancelAgentRun: vi.fn(),
  startAgentRun: vi.fn(), getAgentAuthorArtifact: vi.fn(),
}))

const busMocks = vi.hoisted(() => ({
  getAgentBusMailboxes: vi.fn(), setAgentBusMailboxMode: vi.fn(),
  listAgentBusHeldDeliveries: vi.fn(), releaseAgentBusHeldDelivery: vi.fn(),
  listBusInbox: vi.fn(), listRecentBusInbox: vi.fn(), sendBusMessage: vi.fn(),
  getBusMailboxMode: vi.fn(), releaseHeldBusDelivery: vi.fn(), setBusMailboxMode: vi.fn(), subscribeBusChanges: vi.fn(),
}))

const commands = vi.hoisted(() => ({
  openLocalPullRequest: vi.fn(), createLocalPullRequest: vi.fn(), advanceLocalPullRequest: vi.fn(),
}))

vi.mock('@/api/agentRuns', () => ({ ...mocks, AgentRunApiError: class extends Error {} }))
vi.mock('@/api/agentBus', () => ({
  ...busMocks,
  AgentBusApiError: class extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
}))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(commands) }
})

enableAutoUnmount(afterEach)
afterEach(() => { vi.unstubAllGlobals() })
beforeEach(() => {
  for (const mock of Object.values(mocks)) mock.mockReset()
  for (const mock of Object.values(busMocks)) mock.mockReset()
  busMocks.getAgentBusMailboxes.mockResolvedValue([])
  busMocks.setAgentBusMailboxMode.mockResolvedValue(undefined)
  busMocks.listAgentBusHeldDeliveries.mockResolvedValue({ rows: [], nextSeq: 0, hasMore: false })
  busMocks.releaseAgentBusHeldDelivery.mockResolvedValue(undefined)
  for (const mock of Object.values(commands)) mock.mockReset()
  mocks.listAgentRuns.mockResolvedValue({ rows: [agentRun()], nextCursor: null })
  mocks.getAgentRunReplay.mockResolvedValue(agentReplay())
  mocks.getAgentRunDetail.mockResolvedValue({ run: agentRun(), worktreeAvailability: 'none', steps: [], artifacts: [], nextStepSequence: null, nextArtifactId: null })
  mocks.listAgentWorktreeOwners.mockResolvedValue(agentOwners())
  mocks.subscribeAgentRuns.mockResolvedValue(vi.fn())
  mocks.pauseAgentRun.mockResolvedValue(agentRun({ state: 'paused', revision: 5 }))
  mocks.resumeAgentRun.mockResolvedValue(agentRun({ state: 'running', revision: 6 }))
  mocks.cancelAgentRun.mockResolvedValue(agentRun({ state: 'cancelled', revision: 7 }))
  commands.openLocalPullRequest.mockResolvedValue({ status: 'ok', data: { kind: 'Missing' } })
})

function mountView(path: string | null = AGENT_TEST_REPOSITORY, targetRunId: string | null = null) {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.repoPath = path
  if (targetRunId !== null) useShellStore(pinia).openAgentRun(targetRunId)
  const wrapper = mount(GcAgentsView, { props: { busPrincipalId: null }, global: { plugins: [pinia] } })
  return { wrapper, repository, pinia }
}

describe('GcAgentsView', () => {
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
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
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
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledWith(runId)
    expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentSession"]').element as HTMLSelectElement).value).toBe('hold')
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentSession"]').setValue('refuse')
    await flushPromises()
    expect(busMocks.setAgentBusMailboxMode).toHaveBeenCalledWith(runId, 'session-principal', 'refuse')
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({ code: 'agent_bus_grant_denied', message: 'denied' } as ConstructorParameters<typeof AgentBusApiError>[0]))
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('refuse')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.refusal"]').text()).toBe(AGENT_BUS_COPY.modeChangeDenied)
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
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    expect(busMocks.listAgentBusHeldDeliveries).toHaveBeenCalledTimes(2)
    expect((wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').element as HTMLSelectElement).value).toBe('accept')
    expect(wrapper.get('[data-ui="agent-mailboxes.refusal"]').text()).toBe(AGENT_BUS_COPY.heldUnavailable)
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
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    expect(busMocks.listAgentBusHeldDeliveries).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').attributes('disabled')).toBeDefined()
    expect(failHeld).toBeDefined()
    failHeld?.()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.refusal"]').text()).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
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
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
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
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.refusal"]').text()).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
  })

  it('shows unavailable when the repository directory disappears after selection', async () => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([{ principalId: runId, kind: 'agentRun', mode: 'accept' }])
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({
      code: 'repo', message: 'No such file or directory',
    }))
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.refusal"]').text()).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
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
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.held.agentRun"]').text()).toContain('stale-message')
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({
      code: 'validation', message: 'repository identity changed while the Git operation was queued',
    }))
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('accept')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.refusal"]').text()).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="agent-mailboxes.held.agentRun"]').exists()).toBe(false)
  })

  it.each([
    ['the selected run is removed', 'agent_run_not_found'],
    ['the selected run session disappears', 'agent_run_session_unavailable'],
    ['the selected run worktree disappears', 'agent_run_worktree_changed'],
    ['the selected repository path is replaced', 'repository_path_unavailable'],
  ])('shows unavailable and hides selected inboxes when %s', async (_situation, code) => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([{ principalId: runId, kind: 'agentRun', mode: 'accept' }])
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    busMocks.setAgentBusMailboxMode.mockRejectedValueOnce(new AgentBusApiError({ code, message: 'run unavailable' }))
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentRun"]').setValue('hold')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.refusal"]').text()).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
  })

  it('refreshes selected run inboxes when a session is created or retired', async () => {
    const runId = agentRun().runId
    const runMailbox = { principalId: runId, kind: 'agentRun', mode: 'accept' }
    const sessionMailbox = { principalId: 'new-session', kind: 'agentSession', mode: 'accept' }
    busMocks.getAgentBusMailboxes
      .mockResolvedValueOnce([runMailbox])
      .mockResolvedValueOnce([runMailbox, sessionMailbox])
      .mockResolvedValueOnce([runMailbox])
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentSession"]').exists()).toBe(false)
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ state: 'running', revision: 5, sequence: 1 }))
    await flushPromises()
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(2)
    await wrapper.get('[data-ui="agent-mailboxes.mode.agentSession"]').setValue('refuse')
    await flushPromises()
    expect(busMocks.setAgentBusMailboxMode).toHaveBeenCalledWith(runId, sessionMailbox.principalId, 'refuse')
    receive(agentEvent({ state: 'running', revision: 6, sequence: 2 }))
    await flushPromises()
    expect(busMocks.getAgentBusMailboxes).toHaveBeenCalledTimes(3)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentSession"]').exists()).toBe(false)
  })

  it('hides selected inboxes when the repository becomes unavailable after runs load', async () => {
    const runId = agentRun().runId
    busMocks.getAgentBusMailboxes.mockResolvedValue([
      { principalId: runId, kind: 'agentRun', mode: 'accept' },
    ])
    const { wrapper, pinia } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-mailboxes.panel"]').exists()).toBe(true)
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({
      state: 'repositoryUnavailable', value: { repositoryPath: AGENT_TEST_REPOSITORY },
    })
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ state: 'running', revision: 5, sequence: 1 }))
    await flushPromises()
    expect(useAgentRunsStore(pinia).runs[runId]).toBeDefined()
    expect(wrapper.find('[data-ui="agent-mailboxes.panel"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).toContain(AGENT_RUN_COPY.unavailable)
    expect(busMocks.setAgentBusMailboxMode).not.toHaveBeenCalled()
  })

  it('shows the typed unavailable mailbox state when its repository admission expires', async () => {
    busMocks.getAgentBusMailboxes.mockRejectedValueOnce(new AgentBusApiError({
      code: 'repository_not_in_session', message: 'repository unavailable',
    }))
    const runId = agentRun().runId
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-tooling.select.${runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-mailboxes.refusal"]').text()).toBe(AGENT_BUS_COPY.modeChangeUnavailable)
    expect(wrapper.find('[data-ui="agent-mailboxes.mode.agentRun"]').exists()).toBe(false)
  })

  it('starts an isolated author run at the checked out commit', async () => {
    vi.stubGlobal('crypto', { randomUUID: () => '00000000-0000-0000-0000-000000000001' })
    const { wrapper, repository } = mountView()
    repository.branches = [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch',
      remoteName: null, targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 }]
    mocks.startAgentRun.mockResolvedValue(agentRun({ kind: 'author' }))
    await flushPromises()
    await wrapper.get('[data-ui="agent-author.title"]').setValue('Agent change')
    await wrapper.get('[data-ui="agent-author.instructions"]').setValue('Implement the change and commit it')
    await wrapper.get('[data-ui="agent-author.start"]').trigger('click')
    await flushPromises()
    expect(mocks.startAgentRun).toHaveBeenCalledWith(expect.objectContaining({
      repositoryPath: AGENT_TEST_REPOSITORY,
      kind: 'author', taskRef: `author:${'a'.repeat(40)}:Agent change`, requiredIsolation: 'microVm',
    }))
  })

  it('publishes a completed author commit through local pull request IPC', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    mocks.getAgentAuthorArtifact.mockResolvedValue({ kind: 'New', data: {
      id: 'local-run', title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40),
    } })
    commands.createLocalPullRequest.mockResolvedValue({ status: 'ok', data: { kind: 'Refused', data: { reason: { kind: 'Busy' } } } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(commands.createLocalPullRequest).toHaveBeenCalledWith({
      repository_path: AGENT_TEST_REPOSITORY,
      id: 'local-run', title: 'Agent change',
      base: { kind: 'Commit', data: { oid: 'a'.repeat(40) } },
      head: { kind: 'Commit', data: { oid: 'b'.repeat(40) } },
    })
    expect(wrapper.text()).toContain(AGENT_RUN_COPY.publishFailed)
  })

  it('advances an existing local pull request with the reviewed revision guard', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    mocks.getAgentAuthorArtifact.mockResolvedValue({ kind: 'Revision', data: {
      id: 'local-review', expected_revision_oid: 'c'.repeat(40), head_oid: 'd'.repeat(40),
    } })
    commands.advanceLocalPullRequest.mockResolvedValue({ status: 'ok', data: { kind: 'Refused', data: { reason: { kind: 'Changed' } } } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(commands.advanceLocalPullRequest).toHaveBeenCalledWith({
      repository_path: AGENT_TEST_REPOSITORY,
      id: 'local-review', expected_revision_oid: 'c'.repeat(40),
      head: { kind: 'Commit', data: { oid: 'd'.repeat(40) } },
    })
    expect(wrapper.text()).toContain(AGENT_RUN_COPY.publishFailed)
  })

  it('opens an existing local pull request without creating it twice', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    mocks.getAgentAuthorArtifact.mockResolvedValue({ kind: 'New', data: {
      id: 'local-run', title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40),
    } })
    const record = { id: 'local-run', title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40) }
    commands.openLocalPullRequest.mockResolvedValue({ status: 'ok', data: { kind: 'Found', data: { record } } })
    const { wrapper, pinia } = mountView()
    const open = vi.spyOn(useWorkspaceStore(pinia), 'openLocalReviewTab').mockReturnValue('local-tab')
    vi.spyOn(useShellStore(pinia), 'navigate').mockImplementation(() => undefined)
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(open).toHaveBeenCalledWith({ repoPath: AGENT_TEST_REPOSITORY, localPullRequestId: 'local-run' }, 'Agent change')
    expect(commands.createLocalPullRequest).not.toHaveBeenCalled()
  })

  it('renders an unavailable author artifact without opening or creating a review', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    mocks.getAgentAuthorArtifact.mockResolvedValue({ kind: 'Unavailable', data: { reason: 'WorktreeMissing' } })
    const { wrapper } = mountView()
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain(AGENT_RUN_COPY.publishUnavailable)
    expect(commands.openLocalPullRequest).not.toHaveBeenCalled()
    expect(commands.createLocalPullRequest).not.toHaveBeenCalled()
  })

  it('reopens and verifies a concurrently created pull request after a create race', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    mocks.getAgentAuthorArtifact.mockResolvedValue({ kind: 'New', data: {
      id: 'local-run', title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40),
    } })
    const record = { id: 'local-run', title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40) }
    commands.openLocalPullRequest
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'Missing' } })
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'Found', data: { record } } })
    commands.createLocalPullRequest.mockResolvedValue({ status: 'ok', data: {
      kind: 'Refused', data: { reason: { kind: 'AlreadyExists', data: { observedRevisionOid: null } } },
    } })
    const { wrapper, pinia } = mountView()
    const open = vi.spyOn(useWorkspaceStore(pinia), 'openLocalReviewTab').mockReturnValue('local-tab')
    vi.spyOn(useShellStore(pinia), 'navigate').mockImplementation(() => undefined)
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(commands.openLocalPullRequest).toHaveBeenCalledTimes(2)
    expect(open).toHaveBeenCalledWith({ repoPath: AGENT_TEST_REPOSITORY, localPullRequestId: 'local-run' }, 'Agent change')
    expect(wrapper.text()).toContain(AGENT_RUN_COPY.publishSucceeded)
  })

  it('rejects a create race when the reopened pull request has another head', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    mocks.getAgentAuthorArtifact.mockResolvedValue({ kind: 'New', data: {
      id: 'local-run', title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40),
    } })
    const record = { id: 'local-run', title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'c'.repeat(40) }
    commands.openLocalPullRequest
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'Missing' } })
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'Found', data: { record } } })
    commands.createLocalPullRequest.mockResolvedValue({ status: 'ok', data: {
      kind: 'Refused', data: { reason: { kind: 'AlreadyExists', data: { observedRevisionOid: null } } },
    } })
    const { wrapper, pinia } = mountView()
    const open = vi.spyOn(useWorkspaceStore(pinia), 'openLocalReviewTab').mockReturnValue('local-tab')
    await flushPromises()
    await wrapper.get(`[data-ui="agent-author.publish.${agentRun().runId}"]`).trigger('click')
    await flushPromises()
    expect(open).not.toHaveBeenCalled()
    expect(wrapper.text()).toContain(AGENT_RUN_COPY.publishFailed)
  })

  it('does not open an author review after its repository disappears during refresh', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    mocks.getAgentAuthorArtifact.mockResolvedValue({ kind: 'New', data: {
      id: 'local-run', title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40),
    } })
    commands.createLocalPullRequest.mockResolvedValue({ status: 'ok', data: { kind: 'Created', data: {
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
    mocks.listAgentRuns.mockResolvedValueOnce({
      rows: [agentRun({ state: 'failed', failure: 'sessionUnavailable' as AgentRun['failure'] })], nextCursor: null,
    })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.unavailable-reason"]').text()).toBe(AGENT_RUN_COPY.sessionUnavailable)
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
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).toContain(AGENT_RUN_COPY.unavailable)
    expect(wrapper.get('[data-ui="agent-bus.unavailable"]').text()).toContain(AGENT_BUS_COPY.unavailable)
    expect(mocks.listAgentRuns).not.toHaveBeenCalled()
  })

  it('renders the backend repository-unavailable outcome without loading runs', async () => {
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({ state: 'repositoryUnavailable', value: { repositoryPath: AGENT_TEST_REPOSITORY } })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.unavailable"]').text()).toContain(AGENT_RUN_COPY.unavailable)
    expect(mocks.listAgentRuns).not.toHaveBeenCalled()
  })

  it('renders the empty state when the run list is empty', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [], nextCursor: null })
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-runs.empty"]').text()).toContain(AGENT_RUN_COPY.empty)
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
    expect(wrapper.get('[data-ui="agent-runs.worktrees"]').text()).toContain(AGENT_RUN_COPY.worktreeUnavailable)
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

  it('opens a historical run directly even when the repository is unavailable', async () => {
    mocks.getAgentRunDetail.mockResolvedValueOnce({
      run: agentRun({ disposition: 'removed' }), worktreeAvailability: 'removed', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
    })
    const { wrapper } = mountView(null, agentRun().runId)
    await flushPromises()
    expect(wrapper.find('[data-ui="agent-runs.unavailable"]').exists()).toBe(true)
    expect(mocks.getAgentRunDetail).toHaveBeenCalledWith(agentRun().runId, null, null)
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain(agentRun().runId)
  })

  it('keeps a linked author run history open while showing publication controls', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ kind: 'author', state: 'completed' })], nextCursor: null })
    const { wrapper } = mountView(AGENT_TEST_REPOSITORY, agentRun().runId)
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-history.ready"]').text()).toContain(agentRun().runId)
    expect(wrapper.find(`[data-ui="agent-author.publish.${agentRun().runId}"]`).exists()).toBe(true)
  })
})
