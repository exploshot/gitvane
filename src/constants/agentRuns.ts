import type { AgentRun } from '@/types/generated/bindings'

export const AGENT_RUN_PAGE_LIMIT = 100
export const AGENT_HISTORY_CHUNK_MAX_BYTES = 64 * 1024
export const AGENT_HISTORY_MAX_ARTIFACT_BYTES = 8 * 1024 * 1024
export const AGENT_HISTORY_DOWNLOAD_URL_LIFETIME_MS = 60_000
export const AGENT_HISTORY_INVALID_CURSOR = 'Invalid agent history cursor or limit'
export const AGENT_HISTORY_INVALID_RESPONSE = 'Invalid agent history response'
export const AGENT_HISTORY_INVALID_ARTIFACT = 'Invalid artifact read'
export const AGENT_HISTORY_INVALID_ARTIFACT_RESPONSE = 'Invalid artifact response'
export const AGENT_HISTORY_WORKTREE_AVAILABILITY = ['none', 'available', 'removed', 'missing', 'unavailable'] as const

export const AGENT_RUN_GROUPS = ['queued', 'waiting', 'running', 'paused', 'completed', 'failed', 'cancelled', 'blocked'] as const
export type AgentRunGroup = typeof AGENT_RUN_GROUPS[number]

export function agentRunGroup(state: AgentRun['state']): AgentRunGroup {
  switch (state) {
    case 'queued': return 'queued'
    case 'waitingForAccount': return 'waiting'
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
  history: 'Run history',
  openRun: 'Open agent run',
  historyLoading: 'Loading run history…',
  historyUnavailable: 'Run history unavailable',
  historyUnavailableDetail: 'This run is missing or cannot be opened.',
  historyFailed: 'Run history could not be loaded.',
  historyRetry: 'Retry history',
  steps: 'Steps',
  artifacts: 'Artifacts',
  noSteps: 'No recorded steps.',
  noArtifacts: 'No recorded artifacts.',
  moreHistory: 'Load more history',
  downloadArtifact: 'Download',
  downloadFailed: 'Artifact could not be downloaded.',
  worktreeRemoved: 'Worktree removed',
  worktreeMissing: 'Worktree missing',
  pause: 'Pause',
  resume: 'Resume',
  cancel: 'Cancel',
  waitingForAccount: 'Waiting for an account',
  resetAt: 'Next account reset',
  groups: {
    queued: 'Queued', waiting: 'Waiting', running: 'Running', paused: 'Paused', completed: 'Completed',
    failed: 'Failed', cancelled: 'Cancelled', blocked: 'Blocked',
  },
} as const
