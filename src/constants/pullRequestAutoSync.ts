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
  description: 'On opening an empty or stale list, relevant inbox changes, and completed fetches or pushes. Transport failures wait before retrying.',
} as const
