import { describe, expect, it } from 'vitest'
import type { AgentRun } from '@/types/generated/bindings'
import { AGENT_RUN_COPY, agentRunFailureCode, agentRunUnavailableReason } from '../agentRuns'

describe('agent run failure copy', () => {
  it('shows the guest CLI exit and its diagnostic', () => {
    const failure = {
      agentCliExited: {
        code: 1,
        diagnostic: 'workspace routing discovery failed',
        relayReason: 'eof',
      },
    } as unknown as AgentRun['failure']

    expect(agentRunUnavailableReason(failure)).toBe(
      `${AGENT_RUN_COPY.agentCliExited} 1: workspace routing discovery failed`,
    )
    expect(agentRunFailureCode(failure)).toBe('agentCliExited')
  })

  it('keeps relay EOF separate from a guest CLI exit', () => {
    const failure = { inboxRelayExited: { reason: 'eof' } } as unknown as AgentRun['failure']
    expect(agentRunUnavailableReason(failure)).toBe(AGENT_RUN_COPY.inboxRelayExited)
    expect(agentRunFailureCode(failure)).toBe('inboxRelayExited')
  })
})
