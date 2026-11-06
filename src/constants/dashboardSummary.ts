import { pluralize } from '@/utils/pluralize'

export const DASHBOARD_SUMMARY_COPY = {
  overview: 'Workspace overview',
  repositories: 'Repositories',
  attention: 'Needs attention',
  awaitingReview: 'Awaiting review',
  authored: 'Your pull requests',
  unknown: '—',
  checked: (ready: number, total: number) => ready === total ? `${pluralize(total, 'repository', 'repositories')} checked` : `${ready} checked`,
  currentStatus: (total: number) => `of ${pluralize(total, 'repository', 'repositories')}`,
  partialStatus: (checked: number) => `of ${checked} checked`,
  cached: 'Saved results',
  partialCache: 'Count unavailable',
  rateLimited: 'Rate limit reached',
  newestOnly: 'Newest results only',
  accessible: (value: string, label: string, detail: string) => `${label}: ${value}. ${detail}`,
} as const
