import type { AgentRun } from '@/types/generated/bindings'

export const AGENT_RUN_PAGE_LIMIT = 1000

export const AGENT_RUN_GROUPS = ['queued', 'running', 'paused', 'completed', 'failed', 'cancelled', 'blocked'] as const
export type AgentRunGroup = typeof AGENT_RUN_GROUPS[number]

export function agentRunGroup(state: AgentRun['state']): AgentRunGroup {
  switch (state) {
    case 'queued': return 'queued'
    case 'preparing':
    case 'running':
    case 'pausing': return 'running'
    case 'paused': return 'paused'
    case 'completed': return 'completed'
    case 'failed': return 'failed'
    case 'cancelling':
    case 'cancelled': return 'cancelled'
    case 'recoveryBlocked': return 'blocked'
  }
}

export const AGENT_RUN_COPY = {
  title: 'Agents',
  unavailable: 'Repository unavailable',
  unavailableDetail: 'Open an available repository to inspect agent runs.',
  loading: 'Loading agent runs…',
  failed: 'Agent runs could not be loaded.',
  retry: 'Retry',
  empty: 'No agent runs for this repository.',
  worktrees: 'Worktree ownership',
  worktreeUnavailable: 'Worktree unavailable',
  noOwner: 'Unowned',
  pause: 'Pause',
  resume: 'Resume',
  cancel: 'Cancel',
  groups: {
    queued: 'Queued', running: 'Running', paused: 'Paused', completed: 'Completed',
    failed: 'Failed', cancelled: 'Cancelled', blocked: 'Blocked',
  },
} as const
