import { pluralize } from '@/utils/pluralize'

export const DASHBOARD_SUMMARY_COPY = {
  overview: 'Workspace overview',
  repositories: 'Repositories',
  attention: 'Needs attention',
  awaitingReview: 'Awaiting review',
  authored: 'Your pull requests',
  unknown: '—',
  atLeast: (count: number) => `${count}+`,
  checked: (ready: number, total: number) => `${ready} of ${pluralize(total, 'repository', 'repositories')} checked`,
  currentStatus: (total: number) => `of ${pluralize(total, 'repository', 'repositories')}`,
  partialStatus: (checked: number) => `of ${checked} checked`,
  cached: 'Saved results',
  partialCache: 'Saved results',
  newestOnly: 'Newest results only',
  loadedOfAvailable: (loaded: number, available: number) => `${loaded} of ${available} loaded`,
  accessible: (value: string, label: string, detail: string) => `${label}: ${value}. ${detail}`,
} as const
