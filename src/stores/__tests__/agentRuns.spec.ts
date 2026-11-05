import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { AGENT_TEST_REPOSITORY, agentEvent, agentOwners, agentReplay, agentRun } from '@/tests/support/agentRunFixtures'
import { AgentRunApiError } from '@/api/agentRuns'
import { AGENT_RUN_ALREADY_ADMITTED_CODE, AGENT_RUN_COPY, AGENT_RUN_FAILURE_STAGES, agentRunFailureText } from '@/constants/agentRuns'
import { useAgentRunsStore } from '@/stores/agentRuns'
import { useMessagesStore } from '@/stores/messages'
import type { AgentRun } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({
  listAgentRuns: vi.fn(), getAgentRun: vi.fn(), getAgentRunDetail: vi.fn(), getAgentRunReplay: vi.fn(),
  listAgentWorktreeOwners: vi.fn(), subscribeAgentRuns: vi.fn(),
  pauseAgentRun: vi.fn(), resumeAgentRun: vi.fn(), cancelAgentRun: vi.fn(),
}))

vi.mock('@/api/agentRuns', () => ({
  ...mocks,
  AgentRunApiError: class extends Error {
    constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
  },
}))

beforeEach(() => {
  setActivePinia(createPinia())
  for (const mock of Object.values(mocks)) mock.mockReset()
  mocks.listAgentRuns.mockResolvedValue({ rows: [agentRun()], nextCursor: null })
  mocks.getAgentRun.mockResolvedValue(agentRun())
  mocks.getAgentRunDetail.mockResolvedValue({ run: agentRun() })
  mocks.getAgentRunReplay.mockResolvedValue(agentReplay())
  mocks.listAgentWorktreeOwners.mockResolvedValue(agentOwners())
  mocks.subscribeAgentRuns.mockResolvedValue(vi.fn())
})

describe('agent runs store', () => {
  it.each([
    ['modelRequired', AGENT_RUN_COPY.modelRequired],
    ['modelUnavailable', AGENT_RUN_COPY.modelUnavailable],
    ['modelRejected', AGENT_RUN_COPY.modelRejected],
    ['toolDenied', AGENT_RUN_COPY.toolDenied],
    ['toolStaleGrant', AGENT_RUN_COPY.toolStaleGrant],
    ['toolTimedOut', AGENT_RUN_COPY.toolTimedOut],
    ['toolCancelled', AGENT_RUN_COPY.toolCancelled],
    ['toolResultRejected', AGENT_RUN_COPY.toolResultRejected],
    ['toolPathRejected', AGENT_RUN_COPY.toolPathRejected],
    ['toolLimitExceeded', AGENT_RUN_COPY.toolLimitExceeded],
    ['toolProtocolRejected', AGENT_RUN_COPY.toolProtocolRejected],
    ['toolStreamRejected', AGENT_RUN_COPY.toolStreamRejected],
    ['toolServerActivationRejected', AGENT_RUN_COPY.toolServerActivationRejected],
    ['toolServerLaunchRejected', AGENT_RUN_COPY.toolServerLaunchRejected],
    ['invalidRequest', AGENT_RUN_COPY.invalidRequest],
    ['outputUnread', AGENT_RUN_COPY.outputUnread],
    ['environmentConfigurationInvalid', AGENT_RUN_COPY.environmentConfigurationInvalid],
    ['environmentConfigurationVersion', AGENT_RUN_COPY.environmentConfigurationVersion],
    ['environmentRepositoryUnavailable', AGENT_RUN_COPY.environmentRepositoryUnavailable],
    ['environmentSetupUnsupported', AGENT_RUN_COPY.environmentSetupUnsupported],
    ['environmentSetupFailed', AGENT_RUN_COPY.environmentSetupFailed],
    ['environmentSetupTimedOut', AGENT_RUN_COPY.environmentSetupTimedOut],
    ['environmentNetworkUnavailable', AGENT_RUN_COPY.environmentNetworkUnavailable],
    ['environmentLayerUnavailable', AGENT_RUN_COPY.environmentLayerUnavailable],
    ['environmentRestoreUnavailable', AGENT_RUN_COPY.environmentRestoreUnavailable],
    ['environmentOverlayUnavailable', AGENT_RUN_COPY.environmentOverlayUnavailable],
  ])('publishes %s with typed copy through Messages', async (failure, message) => {
    const run = agentRun({ state: 'running', failure: null })
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'failed', revision: 5, failure: failure as AgentRun['failure'] }))
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
    await flushPromises()
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({
      key: `agent-run:${run.runId}`,
      identity: { kind: 'agent-run', subject: run.runId },
      severity: 'error',
      failure: { kind: 'agent-run', code: failure },
      source: AGENT_RUN_COPY.runFailed,
      text: agentRunFailureText(failure as AgentRun['failure'], 'failed'),
    })
    expect(messages[0].text).toContain(message)
    expect(messages[0].text).not.toBe(message)
  })

  describe('failure publishing at launch', () => {
    const failedRun = (failure: string, revision = 4): AgentRun =>
      agentRun({ state: 'failed', revision, failure: failure as AgentRun['failure'] })
    const receiveEvent = (): ((event: ReturnType<typeof agentEvent>) => void) =>
      mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    const HISTORIC_RUNS = 3

    it('does not republish historic failed runs when the repository opens', async () => {
      const rows = Array.from({ length: HISTORIC_RUNS }, (_, index) =>
        agentRun({ runId: `0000000000000000000000000000010${index}`, state: 'failed', failure: 'runnerLost' as AgentRun['failure'] }))
      mocks.listAgentRuns.mockResolvedValueOnce({ rows, nextCursor: null })
      await useAgentRunsStore().open(AGENT_TEST_REPOSITORY)
      expect(Object.keys(useAgentRunsStore().runs)).toHaveLength(HISTORIC_RUNS)
      expect(useMessagesStore().items).toHaveLength(0)
    })

    it('publishes a live failure once with a count of one', async () => {
      const store = useAgentRunsStore()
      await store.open(AGENT_TEST_REPOSITORY)
      mocks.getAgentRun.mockResolvedValue(failedRun('admission', 5))
      receiveEvent()(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
      await flushPromises()
      receiveEvent()(agentEvent({ sequence: 2, state: 'failed', revision: 5 }))
      await flushPromises()
      const messages = useMessagesStore().items
      expect(messages).toHaveLength(1)
      expect(messages[0]).toMatchObject({
        count: 1,
        text: `${AGENT_RUN_FAILURE_STAGES.admission}: ${AGENT_RUN_COPY.admission}`,
      })
    })

    it('does not republish an unchanged failure after a gap refetch', async () => {
      const store = useAgentRunsStore()
      await store.open(AGENT_TEST_REPOSITORY)
      mocks.getAgentRun.mockResolvedValue(failedRun('runnerLost', 5))
      receiveEvent()(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
      await flushPromises()
      expect(useMessagesStore().items).toHaveLength(1)
      mocks.listAgentRuns.mockResolvedValue({ rows: [failedRun('runnerLost', 5)], nextCursor: null })
      receiveEvent()(agentEvent({ sequence: 9, state: 'failed', revision: 5 }))
      await flushPromises()
      expect(useMessagesStore().items).toHaveLength(1)
      expect(useMessagesStore().items[0]).toMatchObject({ count: 1 })
    })

    it('replaces a published failure changed while the repository was closed', async () => {
      const store = useAgentRunsStore()
      await store.open(AGENT_TEST_REPOSITORY)
      mocks.getAgentRun.mockResolvedValueOnce(failedRun('runnerLost', 5))
      receiveEvent()(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
      await flushPromises()
      expect(useMessagesStore().items).toMatchObject([{
        count: 1, text: `${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_COPY.runnerLost}`,
      }])
      await store.open(null)
      mocks.listAgentRuns.mockResolvedValueOnce({ rows: [failedRun('runnerLost', 5)], nextCursor: null })
      await store.open(AGENT_TEST_REPOSITORY)
      expect(useMessagesStore().items).toMatchObject([{
        count: 1, text: `${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_COPY.runnerLost}`,
      }])
      await store.open(null)
      mocks.listAgentRuns.mockResolvedValueOnce({ rows: [failedRun('runnerFailed', 6)], nextCursor: null })
      mocks.getAgentRun.mockResolvedValue(failedRun('runnerFailed', 6))
      await store.open(AGENT_TEST_REPOSITORY)
      expect(useMessagesStore().items).toMatchObject([{
        count: 1, text: `${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_COPY.runnerFailed}`,
      }])
      receiveEvent()(agentEvent({ sequence: 1, state: 'failed', revision: 6 }))
      await flushPromises()
      expect(useMessagesStore().items).toMatchObject([{
        count: 1, text: `${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_COPY.runnerFailed}`,
      }])
    })

    it('publishes a gap failure only after every run page loads', async () => {
      const store = useAgentRunsStore()
      await store.open(AGENT_TEST_REPOSITORY)
      const failed = failedRun('runnerLost', 5)
      mocks.listAgentRuns.mockResolvedValueOnce({ rows: [failed], nextCursor: 'next-page' })
        .mockRejectedValueOnce(new Error('Later page unavailable'))
        .mockResolvedValueOnce({ rows: [failed], nextCursor: 'next-page' })
        .mockResolvedValueOnce({ rows: [], nextCursor: null })
      receiveEvent()(agentEvent({ sequence: 9, state: 'failed', revision: 5 }))
      await flushPromises()
      expect(store.runs[failed.runId].state).toBe('running')
      expect(useMessagesStore().items.length).toBeGreaterThan(0)
      expect(useMessagesStore().items.filter(item => item.failure?.kind === 'agent-run')).toHaveLength(0)
      receiveEvent()(agentEvent({ sequence: 9, state: 'failed', revision: 5 }))
      await flushPromises()
      expect(store.runs[failed.runId]).toEqual(failed)
      const failures = useMessagesStore().items.filter(item => item.failure?.kind === 'agent-run')
      expect(failures).toHaveLength(1)
      expect(failures[0]).toMatchObject({ count: 1,
        text: `${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_COPY.runnerLost}` })
    })

    it('publishes again when the failure transitions to a different cause', async () => {
      const store = useAgentRunsStore()
      await store.open(AGENT_TEST_REPOSITORY)
      mocks.getAgentRun.mockResolvedValueOnce(failedRun('runnerLost', 5))
      receiveEvent()(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
      await flushPromises()
      mocks.getAgentRun.mockResolvedValueOnce(failedRun('runnerFailed', 6))
      receiveEvent()(agentEvent({ sequence: 2, state: 'failed', revision: 6 }))
      await flushPromises()
      expect(useMessagesStore().items).toHaveLength(1)
      expect(useMessagesStore().items[0].text).toContain(AGENT_RUN_COPY.runnerFailed)
    })

    it('publishes a changed validation reason under the same failure code', async () => {
      const store = useAgentRunsStore()
      await store.open(AGENT_TEST_REPOSITORY)
      const first: AgentRun['failure'] = { validation: { reason: 'first field' } }
      const second: AgentRun['failure'] = { validation: { reason: 'second field' } }
      mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'failed', revision: 5, failure: first }))
      receiveEvent()(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
      await flushPromises()
      expect(useMessagesStore().items).toMatchObject([{
        failure: { kind: 'agent-run', code: 'validation' },
        text: `${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.validation('first field')}`,
      }])
      mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'failed', revision: 6, failure: second }))
      receiveEvent()(agentEvent({ sequence: 2, state: 'failed', revision: 6 }))
      await flushPromises()
      expect(useMessagesStore().items).toMatchObject([{
        count: 1, failure: { kind: 'agent-run', code: 'validation' },
        text: `${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.validation('second field')}`,
      }])
    })

    it.each([
      [
        'agent CLI diagnostic',
        { agentCliExited: { code: 1, diagnostic: 'first diagnostic', stderrTail: null, relayReason: 'eof' } },
        { agentCliExited: { code: 1, diagnostic: 'later diagnostic', stderrTail: null, relayReason: 'eof' } },
      ],
      [
        'inbox relay cause',
        { inboxRelayExited: { reason: 'eof' } },
        { inboxRelayExited: { reason: 'writeError' } },
      ],
    ] satisfies [string, AgentRun['failure'], AgentRun['failure']][])('republishes a changed %s in the same state', async (_, initial, changed) => {
      const store = useAgentRunsStore()
      await store.open(AGENT_TEST_REPOSITORY)
      const messages = useMessagesStore()
      const add = vi.spyOn(messages, 'add')
      const receive = receiveEvent()
      mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'failed', revision: 5,
        failure: initial }))
      receive(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
      await flushPromises()
      mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'failed', revision: 6,
        failure: changed }))
      receive(agentEvent({ sequence: 2, state: 'failed', revision: 6 }))
      await flushPromises()
      expect(messages.items).toHaveLength(1)
      expect(add).toHaveBeenCalledTimes(2)
    })
  })

  it('publishes a live environment refusal to Messages', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({
      state: 'failed', revision: 5,
      failure: 'environmentLayerUnavailable' as ReturnType<typeof agentRun>['failure'],
    }))
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
    await flushPromises()
    expect(useMessagesStore().items).toEqual(expect.arrayContaining([
      expect.objectContaining({ severity: 'error',
        text: AGENT_RUN_COPY.failureText(AGENT_RUN_FAILURE_STAGES.preflight, AGENT_RUN_COPY.environmentLayerUnavailable) }),
    ]))
  })

  it('reports a worktree change during reconciliation as a recovery block', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'recoveryBlocked', revision: 5,
      failure: 'worktreeChanged' as AgentRun['failure'] }))
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ sequence: 1, state: 'recoveryBlocked', revision: 5 }))
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0].text)
      .toBe(`${AGENT_RUN_FAILURE_STAGES.recovering}: ${AGENT_RUN_COPY.worktreeChanged}`)
  })

  it.each(['repository_not_found', 'repository_path_unavailable', 'agent_environment_repository_unavailable', 'repository_endpoint_unsupported'])('clears cached runs when %s makes the repository unavailable', async code => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(Object.keys(store.runs)).toHaveLength(1)
    mocks.pauseAgentRun.mockRejectedValueOnce(new AgentRunApiError({ code, message: 'Repository unavailable' } as never))
    await store.act(agentRun(), 'pause')
    expect(store.phase).toBe('repositoryUnavailable')
    expect(store.runs).toEqual({})
    expect(useMessagesStore().items).toMatchObject([{ text: 'Repository unavailable', count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
  })
  it('classifies an ungranted repository separately from a missing repository', async () => {
    const store = useAgentRunsStore()
    mocks.listAgentRuns.mockRejectedValueOnce(new AgentRunApiError({
      code: 'repository_not_in_session', message: 'grant denied',
    }))
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('authorization')
    mocks.listAgentRuns.mockRejectedValueOnce(new AgentRunApiError({
      code: 'repository_not_found', message: 'missing',
    }))
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('repositoryUnavailable')
  })

  it('hides cached running rows when repository ownership becomes unavailable', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.groupedRuns.running).toHaveLength(1)
    mocks.listAgentWorktreeOwners.mockResolvedValueOnce({
      state: 'repositoryUnavailable', value: { repositoryPath: AGENT_TEST_REPOSITORY },
    })
    mocks.cancelAgentRun.mockResolvedValueOnce(agentRun({ revision: 5 }))
    await store.act(agentRun(), 'cancel')
    expect(store.phase).toBe('repositoryUnavailable')
    expect(store.groupedRuns.running).toHaveLength(0)
    expect(store.runs[agentRun().runId]).toBeDefined()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]).toMatchObject({ count: 1 })
  })

  it('refreshes an already admitted run so a second cancel uses its running revision', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    mocks.cancelAgentRun.mockRejectedValueOnce(new AgentRunApiError({
      code: AGENT_RUN_ALREADY_ADMITTED_CODE, message: 'already admitted',
    } as never))
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'running', revision: 5 }))
    await store.act(agentRun(), 'cancel')
    expect(store.phase).toBe('ready')
    expect(store.runs[agentRun().runId].revision).toBe(5)
    mocks.cancelAgentRun.mockResolvedValueOnce(agentRun({ state: 'cancelled', revision: 6 }))
    await store.act(store.runs[agentRun().runId], 'cancel')
    expect(mocks.cancelAgentRun).toHaveBeenLastCalledWith(agentRun().runId, 5)
    expect(store.runs[agentRun().runId].state).toBe('cancelled')
  })

  it('loads the unavailable reason from a live failed event', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({
      state: 'failed', revision: 5, failure: 'sessionUnavailable' as ReturnType<typeof agentRun>['failure'],
    }))
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ sequence: 1, state: 'failed', revision: 5 }))
    await flushPromises()
    expect(store.runs[agentRun().runId].failure).toBe('sessionUnavailable')
  })

  it('refetches the run when a state transition can change its worktree path', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.runs[agentRun().runId].worktreePath).toBeNull()
    const worktreePath = `${AGENT_TEST_REPOSITORY}/.worktrees/run`
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'paused', revision: 5, worktreePath }))
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ sequence: 1, state: 'paused', revision: 5 }))
    await flushPromises()
    expect(store.runs[agentRun().runId].worktreePath).toBe(worktreePath)
  })

  it('refetches the worktree path when creation keeps the run preparing', async () => {
    const preparing = agentRun({ state: 'preparing' })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [preparing], nextCursor: null })
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.runs[preparing.runId].worktreePath).toBeNull()
    const worktreePath = `${AGENT_TEST_REPOSITORY}/.worktrees/run`
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({
      state: 'preparing', revision: preparing.revision + 1, worktreePath,
    }))
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ state: 'preparing', revision: preparing.revision + 1, sequence: 1 }))
    await flushPromises()
    expect(mocks.getAgentRun).toHaveBeenCalledWith(preparing.runId)
    expect(store.runs[preparing.runId]).toMatchObject({
      state: 'preparing', revision: preparing.revision + 1, worktreePath,
    })
    expect(store.lastSequence).toBe(1)
  })

  it('refreshes a known run when history reads fail', async () => {
    const preparing = agentRun({ state: 'preparing' })
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [preparing], nextCursor: null })
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    const worktreePath = `${AGENT_TEST_REPOSITORY}/.worktrees/run`
    const revised = agentRun({ state: 'preparing', revision: preparing.revision + 1, worktreePath })
    mocks.getAgentRun.mockResolvedValueOnce(revised)
    mocks.getAgentRunDetail.mockRejectedValueOnce(new Error('history read failed'))
    const receive = mocks.subscribeAgentRuns.mock.calls[0][2] as (event: ReturnType<typeof agentEvent>) => void
    receive(agentEvent({ state: 'preparing', revision: revised.revision, sequence: 1 }))
    await flushPromises()
    expect(mocks.getAgentRun).toHaveBeenCalledWith(preparing.runId)
    expect(mocks.getAgentRunDetail).not.toHaveBeenCalled()
    expect(store.runs[preparing.runId]).toMatchObject({ revision: revised.revision, worktreePath })
    expect(store.lastSequence).toBe(1)
    expect(store.phase).toBe('ready')
  })

  it('checks an idle inbox through the resume IPC', async () => {
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ state: 'idle' })], nextCursor: null })
    mocks.resumeAgentRun.mockResolvedValueOnce(agentRun({ state: 'queued', revision: 5 }))
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    await store.act(agentRun({ state: 'idle' }), 'checkInbox')
    expect(mocks.resumeAgentRun).toHaveBeenCalledWith(agentRun().runId, 4)
    expect(store.runs[agentRun().runId].state).toBe('queued')
  })

  it('replays from the last applied sequence on reconnect', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('ready')
    expect(mocks.listAgentRuns).toHaveBeenCalledWith(AGENT_TEST_REPOSITORY, null, 100)
    const subscription = mocks.subscribeAgentRuns.mock.calls[0]
    expect(subscription).toHaveLength(6)
    const receive = subscription[2] as (event: ReturnType<typeof agentEvent>) => void
    const reconnect = subscription[5] as () => Promise<number>
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'paused', revision: 5 }))
    receive(agentEvent({ sequence: 1 }))
    await flushPromises()
    expect(store.lastSequence).toBe(1)
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'running', revision: 6 }))
    mocks.getAgentRunReplay.mockResolvedValueOnce(agentReplay({ events: [agentEvent({ sequence: 2, state: 'running', revision: 6 })], nextSequence: 2 }))
    expect(await reconnect()).toBe(2)
    expect(mocks.getAgentRunReplay).toHaveBeenLastCalledWith(AGENT_TEST_REPOSITORY, 1)
    expect(store.runs[agentRun().runId].revision).toBe(6)
  })

  it('refetches authoritative rows when replay reports a gap', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.runs[agentRun().runId]).toBeDefined()
    const subscription = mocks.subscribeAgentRuns.mock.calls[0]
    expect(subscription).toHaveLength(6)
    const receive = subscription[2] as (event: ReturnType<typeof agentEvent>) => void
    const reconnect = subscription[5] as () => Promise<number>
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'paused', revision: 5 }))
    receive(agentEvent({ sequence: 1 }))
    await flushPromises()
    expect(store.lastSequence).toBe(1)
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ state: 'completed', revision: 9 })], nextCursor: null })
    mocks.getAgentRunReplay.mockResolvedValueOnce(agentReplay({ events: [agentEvent({ sequence: 3 })], nextSequence: 3, gapAfterSequence: 1 }))
    expect(await reconnect()).toBe(3)
    expect(mocks.getAgentRunReplay).toHaveBeenLastCalledWith(AGENT_TEST_REPOSITORY, 1)
    expect(mocks.listAgentRuns).toHaveBeenCalledTimes(2)
    expect(store.runs[agentRun().runId].state).toBe('completed')
  })

  it('refetches once for a channel gap and resumes at its next sequence', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('ready')
    const subscription = mocks.subscribeAgentRuns.mock.calls[0]
    expect(subscription).toHaveLength(6)
    const receive = subscription[2] as (event: ReturnType<typeof agentEvent>) => void
    const gap = subscription[3] as (afterSequence: number, nextSequence: number) => void
    const reconnect = subscription[5] as () => Promise<number>
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'paused', revision: 5 }))
    receive(agentEvent({ sequence: 1 }))
    await flushPromises()
    expect(store.lastSequence).toBe(1)
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: [agentRun({ state: 'completed', revision: 9 })], nextCursor: null })
    gap(1, 3)
    await flushPromises()
    expect(mocks.listAgentRuns).toHaveBeenCalledTimes(2)
    expect(mocks.getAgentRunReplay).toHaveBeenCalledTimes(1)
    expect(store.lastSequence).toBe(3)
    expect(store.runs[agentRun().runId].state).toBe('completed')
    receive(agentEvent({ sequence: 4, state: 'running', revision: 8 }))
    await flushPromises()
    expect(store.lastSequence).toBe(4)
    expect(store.runs[agentRun().runId].state).toBe('completed')
    expect(await reconnect()).toBe(4)
    expect(mocks.getAgentRunReplay).toHaveBeenLastCalledWith(AGENT_TEST_REPOSITORY, 4)
  })

  it('keeps repository unavailable when a gap arrives before subscription resolves', async () => {
    const unsubscribe = vi.fn()
    let finishSubscription: (dispose: () => void) => void = () => { throw new Error('subscription not started') }
    mocks.subscribeAgentRuns.mockReturnValueOnce(new Promise(resolve => { finishSubscription = resolve }))
    mocks.listAgentWorktreeOwners
      .mockResolvedValueOnce(agentOwners())
      .mockResolvedValueOnce({ state: 'repositoryUnavailable', value: { repositoryPath: AGENT_TEST_REPOSITORY } })
    const store = useAgentRunsStore()
    const opening = store.open(AGENT_TEST_REPOSITORY)
    await flushPromises()
    expect(mocks.subscribeAgentRuns).toHaveBeenCalledOnce()
    const subscription = mocks.subscribeAgentRuns.mock.calls[0]
    expect(subscription).toHaveLength(6)
    const gap = subscription[3] as (afterSequence: number, nextSequence: number) => void
    gap(0, 1)
    await flushPromises()
    expect(store.phase).toBe('repositoryUnavailable')
    finishSubscription(unsubscribe)
    await opening
    expect(store.phase).toBe('repositoryUnavailable')
    expect(unsubscribe).toHaveBeenCalledOnce()
  })

  it('keeps a newer event revision when an earlier action response arrives', async () => {
    let finishPause: (run: ReturnType<typeof agentRun>) => void = () => { throw new Error('pause not started') }
    mocks.pauseAgentRun.mockReturnValueOnce(new Promise(resolve => { finishPause = resolve }))
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('ready')
    const subscription = mocks.subscribeAgentRuns.mock.calls[0]
    expect(subscription).toHaveLength(6)
    const receive = subscription[2] as (event: ReturnType<typeof agentEvent>) => void
    const action = store.act(agentRun(), 'pause')
    expect(mocks.pauseAgentRun).toHaveBeenCalledWith(agentRun().runId, 4)
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'paused', revision: 6 }))
    receive(agentEvent({ state: 'paused', revision: 6, sequence: 1 }))
    await flushPromises()
    expect(store.runs[agentRun().runId].revision).toBe(6)
    finishPause(agentRun({ state: 'paused', revision: 5 }))
    await action
    expect(store.runs[agentRun().runId].revision).toBe(6)
  })

  it('ignores an older ownership response after a newer event refresh', async () => {
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('ready')
    const subscription = mocks.subscribeAgentRuns.mock.calls[0]
    expect(subscription).toHaveLength(6)
    const receive = subscription[2] as (event: ReturnType<typeof agentEvent>) => void
    let finishOldOwners: (snapshot: ReturnType<typeof agentOwners>) => void = () => { throw new Error('ownership read not started') }
    mocks.listAgentWorktreeOwners.mockReturnValueOnce(new Promise(resolve => { finishOldOwners = resolve }))
    mocks.pauseAgentRun.mockResolvedValueOnce(agentRun({ state: 'paused', revision: 5 }))
    const action = store.act(agentRun(), 'pause')
    await flushPromises()
    expect(mocks.listAgentWorktreeOwners).toHaveBeenCalledTimes(2)
    mocks.getAgentRun.mockResolvedValueOnce(agentRun({ state: 'paused', revision: 6 }))
    receive(agentEvent({ state: 'paused', revision: 6, sequence: 1 }))
    await flushPromises()
    expect(mocks.listAgentWorktreeOwners).toHaveBeenCalledTimes(3)
    expect(store.phase).toBe('ready')
    finishOldOwners({ state: 'repositoryUnavailable', value: { repositoryPath: AGENT_TEST_REPOSITORY } })
    await action
    expect(store.phase).toBe('ready')
  })

  it('groups transitional and blocked states in the seven visible groups', async () => {
    const states = ['queued', 'preparing', 'running', 'pausing', 'paused', 'completed', 'failed', 'cancelling', 'cancelled', 'recoveryBlocked'] as const
    expect(states.length).toBeGreaterThan(0)
    mocks.listAgentRuns.mockResolvedValueOnce({ rows: states.map((state, index) => agentRun({ runId: `${index}`.padStart(32, '0'), state })), nextCursor: null })
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(Object.values(store.groupedRuns).flat()).toHaveLength(states.length)
    expect(store.groupedRuns.running).toHaveLength(3)
    expect(store.groupedRuns.cancelled).toHaveLength(2)
    expect(store.groupedRuns.blocked).toHaveLength(1)
  })

  it('unsubscribes and discards in-flight results on repository change', async () => {
    const unsubscribe = vi.fn()
    mocks.subscribeAgentRuns.mockResolvedValueOnce(unsubscribe)
    const store = useAgentRunsStore()
    await store.open(AGENT_TEST_REPOSITORY)
    expect(store.phase).toBe('ready')
    await store.open(null)
    expect(unsubscribe).toHaveBeenCalledTimes(1)
    expect(store.phase).toBe('repositoryUnavailable')
    expect(Object.keys(store.runs)).toHaveLength(0)
  })
})
