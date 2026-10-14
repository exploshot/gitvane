import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import type { AgentLeaseStatus } from '@/types/generated/bindings'
import type { StatusTone } from '@/constants/shell'

const SECONDS_PER_MINUTE = 60

export function formatLeaseRemaining(remainingMs: number): string {
  const totalSeconds = Math.max(0, Math.floor(remainingMs / MILLISECONDS_PER_SECOND))
  const minutes = Math.floor(totalSeconds / SECONDS_PER_MINUTE)
  const seconds = totalSeconds % SECONDS_PER_MINUTE
  return `${minutes}m ${seconds.toString().padStart(2, '0')}s`
}

export function isStoppableAgentLease(status: AgentLeaseStatus): boolean {
  return status === 'active' || status === 'draining'
}

export function leaseStatusTone(status: AgentLeaseStatus): StatusTone {
  switch (status) {
    case 'active':
    case 'draining':
      return 'warning'
    case 'broken':
      return 'danger'
    case 'expired':
    case 'ownerClosed':
      return 'neutral'
  }
}

const AGENT_LEASE_STATUS_LABELS: Record<AgentLeaseStatus, string> = {
  active: 'Agent active',
  draining: 'Agent draining (reserved)',
  broken: 'Agent broken (reserved)',
  expired: 'Agent expired (reserved)',
  ownerClosed: 'Owner closed (reserved)',
}

export const AGENT_LEASE_COPY = {
  statusTag: (status: AgentLeaseStatus): string => AGENT_LEASE_STATUS_LABELS[status],
  owner: (owner: string) => `Owner: ${owner}`,
  task: (taskId: string) => `Task: ${taskId}`,
  remaining: (label: string) => `Remaining: ${label}`,
  breakLease: 'Stop agent (fences the agent; the worktree stays reserved until the agent exits)',
  confirmBreakLease: 'Stop this agent?',
  confirmBreakLeaseBody: 'This fences the agent immediately, but the worktree stays reserved until '
    + 'the agent exits. It does not free the reservation or return control of the worktree to you.',
  mutationBlocked: 'This worktree is reserved by an agent lease and cannot be modified until its reservation is released.',
  leaseStatusUnknown: 'Agent lease status could not be confirmed; remove and lock are disabled until it can be checked.',
} as const
