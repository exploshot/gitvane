import { LAYER } from '@/constants/layers'
import { ISSUE_TRACKER_CONSTANTS } from '@/types/generated/bindings'

export const ISSUE_HOVER = { delayMs: 300, closeDelayMs: 120, cacheTtlMs: 300_000, cacheCapacity: 500, prefetchCapacity: 32, prefetchConcurrency: 2, prefetchOverscanPx: 320, batchCapacity: 16, width: 380, margin: 12, gap: 8, layer: LAYER.popover, get maxPrefixes() { return ISSUE_TRACKER_CONSTANTS.maxPrefixes }, maxPrefixBytes: 16, maxIssueNumberDigits: 10, maxScanLength: 16_384 } as const
export const ISSUE_PREFETCH_ROOT_SELECTOR = '[data-issue-prefetch-root]'
export const TRACKER_COLOR_CHANNEL_MAX = 255
export const TRACKER_SUBTASK_COUNT_MAX = 0xffff_ffff
export const ISSUE_HOVER_COPY = {
  label: 'Issue details', loading: 'Loading issue…', prefetch: 'Warming issue previews…', notFound: 'This issue was not found or you do not have access.',
  pinned: 'Pinned issue details',
  signInRequired: 'Sign in to this issue tracker to view details.', unavailable: 'Issue details are unavailable. Try again later.',
  open: 'Open issue', close: 'Close issue details', type: 'Type', state: 'Status', priority: 'Priority', assignees: 'Assignees',
  openPullRequest: 'Open in provider',
  unassigned: 'Unassigned', due: 'Due', resolved: 'Resolved', invalidDate: 'Date unavailable', invalidConfig: 'Invalid issue prefix configuration',
  chooseSource: 'Choose an issue source',
  description: 'Description', reporter: 'Reporter', created: 'Created', updated: 'Updated',
  tags: 'Tags', linkedIssues: 'Linked issues', linkedPullRequests: 'Linked pull requests', subtasks: 'Subtasks',
  estimate: 'Estimate', spent: 'Spent', comments: 'Comments', latestComment: 'Latest comment',
  minutes: (count: number) => `${count}m`,
  progress: (resolved: number, total: number) => `${resolved}/${total} resolved`,
} as const
