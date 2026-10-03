import { afterEach, describe, expect, it, vi } from 'vitest'
import { commands } from '@/types/generated/bindings'
import {
  AGENT_RUN_SUBSCRIPTION_RENEW_MS,
  AgentRunApiError,
  subscribeAgentRuns,
} from '@/api/agentRuns'

vi.mock('@tauri-apps/api/core', () => ({ Channel: class { onmessage = () => undefined } }))
vi.mock('@/types/generated/bindings', () => ({ commands: { subscribeAgentRuns: vi.fn() } }))

afterEach(() => {
  vi.useRealTimers()
  vi.resetAllMocks()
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
    const dispose = await subscribeAgentRuns('/qa/gitvane', 0, vi.fn(), onError)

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
