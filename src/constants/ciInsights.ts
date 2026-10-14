import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { UI_LOCALE } from '@/constants/locale'
import type { CiInsightsUnavailableReason } from '@/types/generated/bindings'


export const CI_INSIGHTS_COPY = {
  title: 'CI trends',
  loading: 'Loading CI trends',
  refresh: 'Refresh trends',
  failed: 'Could not load CI trends.',
  flakyChecks: 'Flaky checks',
  check: 'Check',
  flakeRate: 'Flake rate',
  observedHeads: 'Heads observed',
  durationTrend: 'Duration trend',
  slowestJobs: 'Slowest jobs',
  duration: 'Duration',
  noDurations: 'No completed job durations are available.',
  notEnoughData: 'No completed pass or fail heads',
  attempts: (count: number) => `${count} observed attempts`,
  seconds: (count: number) => `${count}s`,
  percent: (count: number) => `${count}%`,
  time: (seconds: number) => new Date(seconds * MILLISECONDS_PER_SECOND).toLocaleString(UI_LOCALE),
  unavailable: {
    repositoryUnavailable: 'CI trends are unavailable for this repository.',
    remoteSession: 'The remote session is unavailable. Reconnect to load CI trends.',
    providerUnavailable: 'The provider is unavailable. Retry when the connection returns.',
    noCheckHistory: 'No check history is available for this branch.',
    historyIncomplete: 'The available check history is incomplete. Retry later.',
  } satisfies Record<CiInsightsUnavailableReason, string>,
} as const
