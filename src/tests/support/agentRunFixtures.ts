import type { AgentRun, AgentRunEvent, AgentRunReplay, AgentWorktreeOwnershipSnapshot } from '@/types/generated/bindings'

export const AGENT_TEST_REPOSITORY = '/work/repository'
export const AGENT_TEST_RUN_ID = '00000000000000000000000000000001'

export function agentRun(patch: Partial<AgentRun> = {}): AgentRun {
  return {
    runId: AGENT_TEST_RUN_ID,
    runGroupId: 'test',
    repositoryId: AGENT_TEST_REPOSITORY,
    displayName: null,
    provider: null,
    ticketRef: null,
    worktreeId: null,
    worktreePath: null,
    kind: 'localTask',
    state: 'running',
    requiredIsolation: 'directProcess',
    actualIsolation: 'directProcess',
    attempt: 1,
    revision: 4,
    disposition: 'none',
    failure: null,
    waitingResetAtMs: null,
    createdAtMs: 1,
    updatedAtMs: 2,
    ...patch,
  }
}

export function agentEvent(patch: Partial<AgentRunEvent> = {}): AgentRunEvent {
  return { runId: AGENT_TEST_RUN_ID, state: 'paused', revision: 5, sequence: 1, failure: null, ...patch }
}

export function agentReplay(patch: Partial<AgentRunReplay> = {}): AgentRunReplay {
  return { events: [], nextSequence: 0, gapAfterSequence: null, ...patch }
}

export function agentOwners(): AgentWorktreeOwnershipSnapshot {
  return { state: 'available', value: { rows: [] } }
}
