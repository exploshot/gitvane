import { afterEach, describe, expect, it, vi } from 'vitest'
import { commands } from '@/types/generated/bindings'
import { LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import { AGENT_RUN_COPY, agentRunUnavailableReason } from '@/constants/agentRuns'
import type { AgentRun } from '@/types/generated/bindings'
import {
  AGENT_RUN_SUBSCRIPTION_RENEW_MS,
  AgentRunApiError,
  getAgentRunDetail,
  getAgentRunStats,
  getModelPoolObservability,
  readAgentArtifactChunk,
  InvalidAuthorArtifactError,
  getAgentAuthorArtifact,
  subscribeAgentRuns,
} from '@/api/agentRuns'
import { AGENT_TEST_RUN_ID, agentRun } from '@/tests/support/agentRunFixtures'

vi.mock('@tauri-apps/api/core', () => ({ Channel: class { onmessage = () => undefined } }))
vi.mock('@/types/generated/bindings', () => ({ commands: {
  subscribeAgentRuns: vi.fn(), getAgentRunDetail: vi.fn(), getModelPoolObservability: vi.fn(), readAgentArtifactChunk: vi.fn(), getAgentAuthorArtifact: vi.fn(),
  getAgentRunStats: vi.fn(),
} }))

afterEach(() => {
  vi.useRealTimers()
  vi.resetAllMocks()
})

describe('agent run unavailable state', () => {
  it('shows the source unavailable reason from queue preflight', () => {
    expect(agentRunUnavailableReason('sourceUnavailable' as AgentRun['failure']))
      .toBe(AGENT_RUN_COPY.runSourceUnavailable)
  })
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
  ])('reports %s through Messages', (failure, message) => {
    expect(agentRunUnavailableReason(failure as AgentRun['failure'])).toBe(message)
  })
  it('reports a generic failure for another nonempty run failure', () => {
    expect(agentRunUnavailableReason('runnerLost' as AgentRun['failure'])).toBe(AGENT_RUN_COPY.runFailed)
  })
})

describe('agent history IPC validation', () => {
  it('reads typed repository agent statistics through IPC', async () => {
    const outcome = { state: 'repositoryUnavailable' } as const
    vi.mocked(commands.getAgentRunStats).mockResolvedValue({ status: 'ok', data: outcome })
    await expect(getAgentRunStats('/qa/gitvane')).resolves.toEqual(outcome)
    expect(commands.getAgentRunStats).toHaveBeenCalledWith('/qa/gitvane')
  })

  it('reads model pool observability through typed IPC', async () => {
    vi.mocked(commands.getModelPoolObservability).mockResolvedValue({ status: 'ok', data: 'unavailable' })
    await expect(getModelPoolObservability(AGENT_TEST_RUN_ID)).resolves.toBe('unavailable')
    expect(commands.getModelPoolObservability).toHaveBeenCalledWith(AGENT_TEST_RUN_ID)
  })

  it('rejects invalid run cursors before IPC', async () => {
    await expect(getAgentRunDetail(AGENT_TEST_RUN_ID, -1)).rejects.toThrow(RangeError)
    expect(commands.getAgentRunDetail).not.toHaveBeenCalled()
  })

  it('rejects a mismatched artifact digest in run detail', async () => {
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: {
      run: agentRun(), userLayer: null, worktreeAvailability: 'none', steps: [],
      artifacts: [{ id: 'a'.repeat(32), runId: AGENT_TEST_RUN_ID, stepSequence: null,
        kind: 'log', sha256Hex: 'invalid', sizeBytes: 1, createdAtMs: 1, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [], egressDenialOverflow: 0,
    } })
    await expect(getAgentRunDetail(AGENT_TEST_RUN_ID)).rejects.toThrow(RangeError)
  })

  it('rejects malformed denial ledger counts from IPC', async () => {
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: {
      run: agentRun(), userLayer: null, worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [{ host: 'api.example.test', port: 443, reason: 'hostNotAllowed',
        count: -1, firstSeenAtMs: 1, lastSeenAtMs: 2 }], egressDenialOverflow: 0,
    } })
    await expect(getAgentRunDetail(AGENT_TEST_RUN_ID)).rejects.toThrow(RangeError)
  })

  it('rejects missing denial ledger entries from IPC', async () => {
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: {
      run: agentRun(), userLayer: null, worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [null], egressDenialOverflow: 0,
    } as never })
    await expect(getAgentRunDetail(AGENT_TEST_RUN_ID)).rejects.toThrow(RangeError)
  })

  it('rejects malformed artifact chunk bytes', async () => {
    vi.mocked(commands.readAgentArtifactChunk).mockResolvedValue({ status: 'ok', data: {
      artifactId: 'a'.repeat(32), offset: 0, bytes: [256], eof: true,
    } })
    await expect(readAgentArtifactChunk('a'.repeat(32), 0)).rejects.toThrow(RangeError)
  })
})

describe('author artifact validation', () => {
  const runId = '0123456789abcdef0123456789abcdef'
  const valid = { kind: 'New', data: {
    id: `local-${runId}`, title: 'Agent change', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(64),
  } }

  it('accepts a matching run and SHA-256 committed artifact', async () => {
    vi.mocked(commands.getAgentAuthorArtifact).mockResolvedValue({ status: 'ok', data: valid as never })
    await expect(getAgentAuthorArtifact(runId)).resolves.toEqual(valid)
  })

  it('rejects an invalid requested run ID before accepting an artifact', async () => {
    vi.mocked(commands.getAgentAuthorArtifact).mockResolvedValue({ status: 'ok', data: valid as never })
    await expect(getAgentAuthorArtifact('invalid-run')).rejects.toBeInstanceOf(InvalidAuthorArtifactError)
  })

  it.each([
    ['unknown variant', { kind: 'Other', data: valid.data }],
    ['different run', { kind: 'New', data: { ...valid.data, id: 'local-other' } }],
    ['invalid head', { kind: 'New', data: { ...valid.data, head_oid: 'not-an-oid' } }],
    ['empty title', { kind: 'New', data: { ...valid.data, title: ' ' } }],
    ['control character title', { kind: 'New', data: { ...valid.data, title: 'Change\u001fsummary' } }],
    ['delete character title', { kind: 'New', data: { ...valid.data, title: 'Change\u007fsummary' } }],
    ['oversized title', { kind: 'New', data: { ...valid.data, title: 'x'.repeat(LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH + 1) } }],
    ['invalid revision', { kind: 'Revision', data: {
      id: 'local-review', expected_revision_oid: 'broken', head_oid: 'b'.repeat(40),
    } }],
  ])('rejects %s with a typed error', async (_name, artifact) => {
    vi.mocked(commands.getAgentAuthorArtifact).mockResolvedValue({ status: 'ok', data: artifact as never })
    await expect(getAgentAuthorArtifact(runId)).rejects.toBeInstanceOf(InvalidAuthorArtifactError)
  })

  it('accepts a typed unavailable artifact without mutation fields', async () => {
    const artifact = { kind: 'Unavailable', data: { reason: 'WorktreeMissing' } }
    vi.mocked(commands.getAgentAuthorArtifact).mockResolvedValue({ status: 'ok', data: artifact as never })
    await expect(getAgentAuthorArtifact(runId)).resolves.toEqual(artifact)
  })
})

describe('agent run subscription renewal', () => {
  it('reports a typed renewal failure and continues replaying until disposed', async () => {
    vi.useFakeTimers()
    const subscribe = vi.mocked(commands.subscribeAgentRuns)
    subscribe
      .mockResolvedValueOnce({ status: 'ok', data: null })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'temporary failure' } })
      .mockResolvedValueOnce({ status: 'ok', data: null })
    const onError = vi.fn()
    const dispose = await subscribeAgentRuns('/qa/gitvane', 0, vi.fn(), vi.fn(), onError)

    await vi.advanceTimersByTimeAsync(AGENT_RUN_SUBSCRIPTION_RENEW_MS)
    expect(subscribe).toHaveBeenCalledTimes(2)
    expect(onError).toHaveBeenCalledOnce()
    expect(onError.mock.calls[0]?.[0]).toBeInstanceOf(AgentRunApiError)
    expect(onError.mock.calls[0]?.[0].ipcError.message).toBe('temporary failure')

    await vi.advanceTimersByTimeAsync(AGENT_RUN_SUBSCRIPTION_RENEW_MS)
    expect(subscribe).toHaveBeenCalledTimes(3)
    dispose()
    await vi.advanceTimersByTimeAsync(AGENT_RUN_SUBSCRIPTION_RENEW_MS)
    expect(subscribe).toHaveBeenCalledTimes(3)
  })
})

describe('agent run gap delivery', () => {
  it('reports a replay gap once and leaves the whole page for authoritative refetch', async () => {
    const subscribe = vi.mocked(commands.subscribeAgentRuns)
    subscribe.mockResolvedValue({ status: 'ok', data: null })
    const order: string[] = []
    const onEvent = vi.fn(() => order.push('event'))
    const onGap = vi.fn(() => order.push('gap'))
    const dispose = await subscribeAgentRuns('/qa/gitvane', 3, onEvent, onGap, vi.fn())
    const channel = subscribe.mock.calls[0]?.[2] as unknown as {
      onmessage: (replay: {
        events: Array<{ runId: string; state: string; revision: number; sequence: number }>
        nextSequence: number
        gapAfterSequence: number | null
      }) => void
    }
    expect(channel).toBeDefined()
    channel.onmessage({
      events: [
        { runId: '00000000000000000000000000000001', state: 'queued', revision: 1, sequence: 4 },
        { runId: '00000000000000000000000000000001', state: 'running', revision: 2, sequence: 6 },
      ],
      nextSequence: 6,
      gapAfterSequence: 4,
    })
    expect(onGap).toHaveBeenCalledWith(4, 6)
    expect(onGap).toHaveBeenCalledOnce()
    expect(onEvent).not.toHaveBeenCalled()
    expect(order).toEqual(['gap'])
    dispose()
  })

  it('detects a channel page lost after the backend has advanced its cursor', async () => {
    const subscribe = vi.mocked(commands.subscribeAgentRuns)
    subscribe.mockResolvedValue({ status: 'ok', data: null })
    const onGap = vi.fn()
    const onEvent = vi.fn()
    const dispose = await subscribeAgentRuns('/qa/gitvane', 3, onEvent, onGap, vi.fn())
    const channel = subscribe.mock.calls[0]?.[2] as unknown as {
      onmessage: (replay: {
        events: Array<{ runId: string; state: string; revision: number; sequence: number }>
        nextSequence: number
        gapAfterSequence: number | null
      }) => void
    }
    expect(channel).toBeDefined()
    channel.onmessage({
      events: [{ runId: '00000000000000000000000000000001', state: 'queued', revision: 1, sequence: 4 }],
      nextSequence: 4,
      gapAfterSequence: null,
    })
    channel.onmessage({
      events: [{ runId: '00000000000000000000000000000001', state: 'running', revision: 3, sequence: 6 }],
      nextSequence: 6,
      gapAfterSequence: null,
    })
    expect(onGap).toHaveBeenCalledOnce()
    expect(onGap).toHaveBeenCalledWith(4, 6)
    expect(onEvent).toHaveBeenCalledTimes(1)
    dispose()
  })
})
