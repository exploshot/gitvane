import { CONFLICT_COPY } from '@/constants/conflict'
import { REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'
import { REBASE_COPY } from '@/constants/rebase'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import type { IconName } from '@/constants/shell'
import { STACK_COPY } from '@/constants/stacks'
import { INSIGHTS_COPY } from '@/constants/repositoryInsights'
import { BRANCH_HEALTH_COPY } from '@/constants/branchHealth'
import type { DiffLineOrigin } from '@/types/generated/bindings'

export type RefTone = 'head' | 'tracked' | 'untracked' | 'remote' | 'tag' | 'pending' | 'trunk'

export const REF_TONES = {
  head: 'border-ref-teal-edge bg-ref-teal text-teal',
  tracked: 'border-ref-blue-edge bg-ref-blue text-blue',
  untracked: 'border-ref-pink-edge bg-ref-pink text-pink',
  remote: 'border-ref-accent-edge bg-ref-accent text-ac2',
  tag: 'border-ref-amber-edge bg-ref-amber text-amber',
  pending: 'border-ref-green-edge bg-ref-green text-green',
  trunk: 'border-ref-green-edge bg-ref-green text-green',
} as const satisfies Record<RefTone, string>

export const REF_ICONS = {
  head: 'branch',
  tracked: 'branch',
  untracked: 'branch',
  remote: 'remote',
  tag: 'tag',
  pending: 'plus',
  trunk: 'branch',
} as const satisfies Record<RefTone, IconName>

export const GRAPH_COLUMNS = {
  rail: 'w-gc-150 shrink-0',
  commit: 'min-w-0 flex-1',
  author: 'w-gc-150 shrink-0',
  when: 'w-gc-96 shrink-0',
  sha: 'w-gc-74 shrink-0',
} as const

export const AVATAR_SIZES = {
  row: 'h-gc-22 w-gc-22 text-gc-10',
  detail: 'h-gc-26 w-gc-26 text-gc-10',
  rail: 'h-gc-30 w-gc-30 text-gc-11',
} as const

export const DIFF_STAT_BAR_TONES = {
  context: 'bg-elev2',
  addition: 'bg-green',
  deletion: 'bg-red',
} as const satisfies Record<DiffLineOrigin, string>

export const DIFF_STAT_BAR_SEGMENTS = 5
export const MILLISECONDS_PER_SECOND = 1000
export const RELATIVE_TIME_NOW_SECONDS = 45
export const REMOTE_NAME_SEPARATOR = '/'
export const FIRST_PARENT_INDEX = 0
export const DETAIL_SHA_LENGTH = 8
export const INITIALS_LENGTH = 2
export const PATH_SEPARATOR_PATTERN = /[\\/]+/

interface RelativeTimeUnit {
  limitSeconds: number
  divisorSeconds: number
  suffix: string
  unit: Intl.RelativeTimeFormatUnit
}

export const RELATIVE_TIME_UNITS = [
  { limitSeconds: 60, divisorSeconds: 1, suffix: 's', unit: 'second' },
  { limitSeconds: 3_600, divisorSeconds: 60, suffix: 'm', unit: 'minute' },
  { limitSeconds: 86_400, divisorSeconds: 3_600, suffix: 'h', unit: 'hour' },
] as const satisfies readonly RelativeTimeUnit[]

export const RELATIVE_TIME_LONGEST_UNIT: RelativeTimeUnit = {
  limitSeconds: Number.POSITIVE_INFINITY, divisorSeconds: 86_400, suffix: 'd', unit: 'day',
}

export const REPOSITORY_SURFACES = [
  { id: 'graph', label: 'Commit graph', icon: 'repository' },
  { id: 'insights', label: INSIGHTS_COPY.heading, icon: 'clock' },
  { id: 'rebase', label: REBASE_COPY.heading, icon: 'listOrdered' },
  { id: 'conflicts', label: CONFLICT_COPY.heading, icon: 'warning' },
  { id: 'compare', label: 'Compare revisions', icon: 'gitCompare' },
  { id: 'pullRequests', label: REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading, icon: 'pullRequests' },
  { id: 'issues', label: REPOSITORY_ISSUES_COPY.navigation, icon: 'circleDot' },
  { id: 'stacks', label: STACK_COPY.heading, icon: 'layers' },
  { id: 'branchHealth', label: BRANCH_HEALTH_COPY.heading, icon: 'branch' },
] as const satisfies readonly { id: string; label: string; icon: IconName }[]

export type RepositorySurface = typeof REPOSITORY_SURFACES[number]['id']
export const DEFAULT_REPOSITORY_SURFACE: RepositorySurface = 'graph'
export const REPOSITORY_SURFACE_COPY = {
  manageWorktrees: 'Manage worktrees',
  hideWorktrees: 'Back to worktree list',
  preview: 'Result preview',
  noPreview: 'Prepare a rebase plan to preview the resulting commits.',
} as const
