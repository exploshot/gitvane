import { afterEach, describe, expect, it, vi } from 'vitest'
import { commands } from '@/types/generated/bindings'
import { LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import {
  AGENT_EGRESS_ALLOWED_PER_RUN_MAX, AGENT_EGRESS_ALLOWED_STATUS_MIN,
  AGENT_EGRESS_ALLOWED_STATUS_MAX, AGENT_EGRESS_HOST_MAX_BYTES,
  AGENT_HISTORY_INVALID_RESPONSE, AGENT_RUN_COPY, agentRunUnavailableReason,
} from '@/constants/agentRuns'
import type { AgentEgressAllowed, AgentRun, AgentRunDetail } from '@/types/generated/bindings'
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
  it('names the typed cause for a lost runner', () => {
    expect(agentRunUnavailableReason('runnerLost' as AgentRun['failure'])).toBe(AGENT_RUN_COPY.runnerLost)
  })
  it('reports a generic failure for an unknown run failure', () => {
    expect(agentRunUnavailableReason('notAFailureCode' as AgentRun['failure'])).toBe(AGENT_RUN_COPY.runFailed)
  })
  it('shows the staged bundle path and both digests', () => {
    const failure: NonNullable<AgentRun['failure']> = { stagedBundleMismatch: {
      path: '/worktree/.gitvane-conflict-bundle.json',
      expectedSha256: '1'.repeat(64),
      actualSha256: '2'.repeat(64),
      expectedBytes: 17,
      actualBytes: 19,
    } }
    const message = agentRunUnavailableReason(failure)
    expect(message).toContain('/worktree/.gitvane-conflict-bundle.json')
    expect(message).toContain('1'.repeat(64))
    expect(message).toContain('2'.repeat(64))
    expect(message).toContain('17 bytes')
    expect(message).toContain('19 bytes')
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
      run: agentRun(), repositoryConflictRunId: null, userLayer: null, worktreeAvailability: 'none', steps: [],
      artifacts: [{ id: 'a'.repeat(32), runId: AGENT_TEST_RUN_ID, stepSequence: null,
        kind: 'log', sha256Hex: 'invalid', sizeBytes: 1, createdAtMs: 1, expiresAtMs: null }],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0,
    } })
    await expect(getAgentRunDetail(AGENT_TEST_RUN_ID)).rejects.toThrow(RangeError)
  })

  it('rejects malformed denial ledger counts from IPC', async () => {
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: {
      run: agentRun(), repositoryConflictRunId: null, userLayer: null, worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [{ host: 'api.example.test', port: 443, reason: 'hostNotAllowed',
        count: -1, firstSeenAtMs: 1, lastSeenAtMs: 2 }], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0,
    } })
    await expect(getAgentRunDetail(AGENT_TEST_RUN_ID)).rejects.toThrow(RangeError)
  })

  it('rejects missing denial ledger entries from IPC', async () => {
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: {
      run: agentRun(), userLayer: null, worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [null], egressDenialOverflow: 0, egressAllowed: [], egressAllowedOverflow: 0,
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

describe('allowed egress history IPC validation', () => {
  const allowed: AgentEgressAllowed = {
    host: 'api.example.test', status: 200, elapsedMs: 25, observedAtMs: 1,
  }

  function detailWithAllowed(patch: Partial<AgentRunDetail> = {}): AgentRunDetail {
    return {
      run: agentRun(), repositoryConflictRunId: null, userLayer: null,
      worktreeAvailability: 'none', steps: [], artifacts: [],
      nextStepSequence: null, nextArtifactId: null,
      egressDenials: [], egressDenialOverflow: 0,
      egressAllowed: [{ ...allowed }], egressAllowedOverflow: 0,
      ...patch,
    }
  }

  async function rejectsAllowedHistory(patch: Record<string, unknown>): Promise<void> {
    const valid = detailWithAllowed()
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: valid })
    const accepted = await getAgentRunDetail(AGENT_TEST_RUN_ID)
    expect(accepted.egressAllowed.length).toBeGreaterThanOrEqual(1)
    expect(accepted).toBe(valid)

    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: { ...valid, ...patch } as AgentRunDetail })
    const result = getAgentRunDetail(AGENT_TEST_RUN_ID)
    await expect(result).rejects.toBeInstanceOf(RangeError)
    await expect(result).rejects.toThrow(AGENT_HISTORY_INVALID_RESPONSE)
  }

  it('accepts empty allowed history', async () => {
    const detail = detailWithAllowed({ egressAllowed: [] })
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: detail })
    await expect(getAgentRunDetail(AGENT_TEST_RUN_ID)).resolves.toBe(detail)
  })

  it.each([
    ['normal record', allowed],
    ['minimum status and zero times', { ...allowed, status: AGENT_EGRESS_ALLOWED_STATUS_MIN, elapsedMs: 0, observedAtMs: 0 }],
    ['maximum status and safe times', { ...allowed, status: AGENT_EGRESS_ALLOWED_STATUS_MAX,
      elapsedMs: Number.MAX_SAFE_INTEGER, observedAtMs: Number.MAX_SAFE_INTEGER }],
    ['maximum host length', { ...allowed, host: 'a'.repeat(AGENT_EGRESS_HOST_MAX_BYTES) }],
    ['IPv4 host', { ...allowed, host: '192.0.2.1' }],
    ['IPv6 host', { ...allowed, host: '2001:db8::1' }],
    ['bracketed IPv6 host', { ...allowed, host: '[2001:db8::1]' }],
    ['invalid host marker', { ...allowed, host: '<invalid>' }],
    ['single domain label', { ...allowed, host: 'localhost' }],
    ['interior domain hyphen', { ...allowed, host: 'api-gateway.example.test' }],
    ['uppercase domain', { ...allowed, host: 'API.Example.TEST' }],
    ['full IPv6 host', { ...allowed, host: '2001:db8:0:0:0:0:0:1' }],
    ['unspecified IPv6 host', { ...allowed, host: '::' }],
    ['IPv6 loopback host', { ...allowed, host: '[::1]' }],
    ['IPv4-mapped IPv6 host', { ...allowed, host: '::ffff:192.0.2.1' }],
    ['bracketed IPv4 host', { ...allowed, host: '[192.0.2.1]' }],
    ['numeric domain outside IPv4 range', { ...allowed, host: '999.0.0.1' }],
    ['numeric domain with leading zero', { ...allowed, host: '01.2.3.4' }],
    ['repeated IPv6 brackets', { ...allowed, host: '[[2001:db8::1]]' }],
    ['unbalanced IPv6 bracket', { ...allowed, host: '[2001:db8::1' }],
    ['unbalanced IPv4 bracket', { ...allowed, host: '192.0.2.1]' }],
  ] as const)('accepts allowed history with %s', async (_name, record) => {
    const detail = detailWithAllowed({ egressAllowed: [record] })
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: detail })
    const result = await getAgentRunDetail(AGENT_TEST_RUN_ID)
    expect(result.egressAllowed.length).toBeGreaterThanOrEqual(1)
    expect(result).toBe(detail)
  })

  it('accepts the allowed history limit and maximum safe overflow', async () => {
    const detail = detailWithAllowed({
      egressAllowed: Array.from({ length: AGENT_EGRESS_ALLOWED_PER_RUN_MAX }, () => ({ ...allowed })),
      egressAllowedOverflow: Number.MAX_SAFE_INTEGER,
    })
    vi.mocked(commands.getAgentRunDetail).mockResolvedValue({ status: 'ok', data: detail })
    const result = await getAgentRunDetail(AGENT_TEST_RUN_ID)
    expect(result.egressAllowed.length).toBeGreaterThanOrEqual(1)
    expect(result.egressAllowed).toHaveLength(AGENT_EGRESS_ALLOWED_PER_RUN_MAX)
    expect(result).toBe(detail)
  })

  it.each([
    ['missing array', undefined], ['null array', null], ['object', {}],
    ['string', 'history'], ['number', 1],
    ['too many records', Array.from({ length: AGENT_EGRESS_ALLOWED_PER_RUN_MAX + 1 }, () => ({ ...allowed }))],
    ['null record', [null]], ['missing record', [undefined]], ['array record', [[]]],
    ['string record', ['record']], ['number record', [1]], ['empty record', [{}]],
    ['invalid second record', [allowed, null]],
  ])('rejects allowed history with %s', async (_name, egressAllowed) => {
    await rejectsAllowedHistory({ egressAllowed })
  })

  it.each([
    ['host', undefined], ['host', null], ['host', 1], ['host', ''],
    ['host', 'https://api.example.test'], ['host', 'api.example.test/path'],
    ['host', 'api.example.test\\path'], ['host', 'api.example.test\n'],
    ['host', 'api example.test'], ['host', 'a'.repeat(AGENT_EGRESS_HOST_MAX_BYTES + 1)],
    ['host', '-api.example.test'], ['host', 'api-.example.test'],
    ['host', '2001:db8:::1'], ['host', '[:::]'],
    ['host', 'api.-example.test'], ['host', 'api.example-.test'],
    ['host', 'api..example.test'], ['host', 'api.example.test.'],
    ['host', '2001:db8:1'], ['host', '1:2:3:4:5:6:7:8:9'],
    ['host', '2001::db8::1'], ['host', '12345::1'],
    ['host', '::ffff:192.0.2.256'], ['host', '::ffff:192.0.2.01'],
    ['host', '[192.0.2.256]'], ['host', '[192.0.2.01]'],
    ['status', undefined], ['status', null], ['status', '200'],
    ['status', AGENT_EGRESS_ALLOWED_STATUS_MIN - 1], ['status', AGENT_EGRESS_ALLOWED_STATUS_MAX + 1],
    ['status', 200.5], ['status', NaN], ['status', Infinity], ['status', Number.MAX_SAFE_INTEGER + 1],
    ['elapsedMs', undefined], ['elapsedMs', null], ['elapsedMs', '1'], ['elapsedMs', -1],
    ['elapsedMs', 0.5], ['elapsedMs', NaN], ['elapsedMs', Infinity], ['elapsedMs', Number.MAX_SAFE_INTEGER + 1],
    ['observedAtMs', undefined], ['observedAtMs', null], ['observedAtMs', '1'], ['observedAtMs', -1],
    ['observedAtMs', 0.5], ['observedAtMs', NaN], ['observedAtMs', Infinity], ['observedAtMs', Number.MAX_SAFE_INTEGER + 1],
  ] as const)('rejects malformed allowed record field %s=%s', async (field, value) => {
    await rejectsAllowedHistory({ egressAllowed: [{ ...allowed, [field]: value }] })
  })

  it.each([undefined, null, '1', -1, 0.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1])(
    'rejects malformed allowed history overflow %s', async egressAllowedOverflow => {
      await rejectsAllowedHistory({ egressAllowedOverflow })
    },
  )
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
