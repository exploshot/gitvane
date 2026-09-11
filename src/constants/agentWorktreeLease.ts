import type { AgentLeaseStatus } from '@/types/generated/bindings'

const MS_PER_SECOND = 1000
const SECONDS_PER_MINUTE = 60

export function isOccupyingAgentLease(status: AgentLeaseStatus): boolean {
  return status === 'active' || status === 'draining'
}

export function formatLeaseRemaining(remainingMs: number): string {
  const totalSeconds = Math.max(0, Math.floor(remainingMs / MS_PER_SECOND))
  const minutes = Math.floor(totalSeconds / SECONDS_PER_MINUTE)
  const seconds = totalSeconds % SECONDS_PER_MINUTE
  return `${minutes}m ${seconds.toString().padStart(2, '0')}s`
}

export const AGENT_LEASE_COPY = {
  badgeTag: 'Agent active',
  owner: (owner: string) => `Owner: ${owner}`,
  task: (taskId: string) => `Task: ${taskId}`,
  remaining: (label: string) => `Remaining: ${label}`,
  breakLease: 'Stop agent (fences the agent; the worktree stays reserved until the agent exits)',
  confirmBreakLease: 'Stop this agent?',
  confirmBreakLeaseBody: 'This fences the agent immediately, but the worktree stays reserved until '
    + 'the agent exits. It does not free the reservation or return control of the worktree to you.',
  mutationBlocked: 'This worktree is reserved by an agent lease and cannot be modified until the agent exits or the lease ends.',
  leaseStatusUnknown: 'Agent lease status could not be confirmed; remove and lock are disabled until it can be checked.',
} as const
