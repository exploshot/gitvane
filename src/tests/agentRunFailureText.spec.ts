import { describe, expect, it } from 'vitest'
import runtimeSource from '../../crates/shared-types/src/agent_runtime.rs?raw'
import {
  AGENT_RUN_COPY, AGENT_RUN_FAILURE_CODES, AGENT_RUN_FAILURE_STAGES, agentRunFailureText,
} from '@/constants/agentRuns'
import type { AgentRun } from '@/types/generated/bindings'

const RUN_FAILURE_ENUM = /pub enum RunFailure \{([^}]*)\}/
const MINIMUM_RUN_FAILURES = 40

function rustRunFailureCodes(): string[] {
  const body = RUN_FAILURE_ENUM.exec(runtimeSource)?.[1]
  if (body === undefined) throw new Error('RunFailure enum not found')
  return body.split(',').map(variant => variant.trim()).filter(variant => variant !== '')
    .map(variant => variant.charAt(0).toLowerCase() + variant.slice(1))
}

describe('agent run failure text', () => {
  const codes = rustRunFailureCodes()

  it('covers every Rust RunFailure variant with a stage', () => {
    expect(codes.length).toBeGreaterThanOrEqual(MINIMUM_RUN_FAILURES)
    expect([...codes].sort()).toEqual([...AGENT_RUN_FAILURE_CODES].sort())
  })

  it('names a stage and a typed cause for every variant, never the generic copy', () => {
    expect(codes.length).toBeGreaterThanOrEqual(MINIMUM_RUN_FAILURES)
    const stages = Object.values(AGENT_RUN_FAILURE_STAGES)
    for (const code of codes) {
      const text = agentRunFailureText(code as AgentRun['failure'], 'failed')
      expect(text, code).not.toBeNull()
      expect(text, code).not.toBe(AGENT_RUN_COPY.runFailed)
      expect(text, code).not.toContain(AGENT_RUN_COPY.runFailed)
      expect(stages.some(stage => text?.startsWith(`${stage}: `)), code).toBe(true)
    }
  })

  it('names the typed cause and stage for microVM admission and runner loss', () => {
    expect(agentRunFailureText('admission' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.microVmPreflight}: ${AGENT_RUN_COPY.admission}`)
    expect(agentRunFailureText('runnerLost' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_COPY.runnerLost}`)
  })

  it('describes isolation refusal without attributing it to a microVM', () => {
    expect(agentRunFailureText('isolationUnavailable' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.isolationUnavailable}`)
  })

  it('names recovery when a running run loses its worktree authority', () => {
    expect(agentRunFailureText('worktreeChanged' as AgentRun['failure'], 'recoveryBlocked'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.recovering}: ${AGENT_RUN_COPY.runSourceUnavailable}`)
    expect(agentRunFailureText('worktreeChanged' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.runSourceUnavailable}`)
  })

  it('has no text for a run without a failure', () => {
    expect(agentRunFailureText(null, 'completed')).toBeNull()
  })
})
