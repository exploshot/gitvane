import { PROVIDER_POLL } from '@/constants/providerPoll'

export const PR_AUTO_SYNC = {
  minimumIntervalMs: PROVIDER_POLL.floorMs,
  failureBackoffMs: PROVIDER_POLL.backoffMs,
  millisecondsPerSecond: PROVIDER_POLL.millisecondsPerSecond,
  maximumTimerDelayMs: PROVIDER_POLL.maximumTimerDelayMs,
  initialDelayMs: 0,
} as const

export const PR_AUTO_SYNC_COPY = {
  label: 'Refresh repository pull requests automatically',
  description: 'On opening a stale list, returning to GitVane, provider changes, and completed fetches or pushes. Checks follow the provider poll interval; failures wait before retrying.',
} as const
