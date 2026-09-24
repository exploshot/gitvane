import { CONFLICT_COPY } from '@/constants/conflict'
import { ISSUE_INTAKE_COPY } from '@/constants/issueTracker'
import { REBASE_COPY } from '@/constants/rebase'
import { REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import type { IconName } from '@/constants/shell'
import { STACK_COPY } from '@/constants/stacks'
import type { DiffLineOrigin } from '@/types/generated/bindings'

export type RefTone = 'head' | 'tracked' | 'untracked' | 'remote' | 'tag' | 'pending'
export type WorkspaceTone = 'muted' | 'current' | 'accent' | 'tag'
export type WorkspaceRowState = 'default' | 'active' | 'current'

export const REF_TONES = {
  head: 'border-ref-teal-edge bg-ref-teal text-teal',
  tracked: 'border-ref-blue-edge bg-ref-blue text-blue',
  untracked: 'border-ref-pink-edge bg-ref-pink text-pink',
  remote: 'border-ref-accent-edge bg-ref-accent text-ac2',
  tag: 'border-ref-amber-edge bg-ref-amber text-amber',
  pending: 'border-ref-green-edge bg-ref-green text-green',
} as const satisfies Record<RefTone, string>

export const REF_ICONS = {
  head: 'branch',
  tracked: 'branch',
  untracked: 'branch',
  remote: 'remote',
  tag: 'tag',
  pending: 'plus',
} as const satisfies Record<RefTone, IconName>

export const WORKSPACE_ICON_TONES = {
  muted: 'text-tx3',
  current: 'text-teal',
  accent: 'text-ac',
  tag: 'text-amber',
} as const satisfies Record<WorkspaceTone, string>

export const WORKSPACE_ROW_STATES = {
  default: 'text-tx2',
  active: 'bg-acbg text-tx',
  current: 'bg-branch-current text-tx',
} as const satisfies Record<WorkspaceRowState, string>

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

export const DIFF_ORIGIN_TONES = {
  context: 'text-tx2',
  addition: 'bg-diff-addition-bg text-diff-addition',
  deletion: 'bg-diff-deletion-bg text-diff-deletion',
} as const satisfies Record<DiffLineOrigin, string>

export const DIFF_GUTTER_TONES = {
  context: 'text-tx3',
  addition: 'text-green',
  deletion: 'text-red',
} as const satisfies Record<DiffLineOrigin, string>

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
  { id: 'rebase', label: REBASE_COPY.heading, icon: 'branch' },
  { id: 'conflicts', label: CONFLICT_COPY.heading, icon: 'warning' },
  { id: 'compare', label: 'Compare revisions', icon: 'file' },
  { id: 'pullRequests', label: REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading, icon: 'pullRequests' },
  { id: 'issues', label: ISSUE_INTAKE_COPY.navigation, icon: 'pullRequests' },
  { id: 'stacks', label: STACK_COPY.heading, icon: 'branch' },
] as const satisfies readonly { id: string; label: string; icon: IconName }[]

export type RepositorySurface = typeof REPOSITORY_SURFACES[number]['id']
export const DEFAULT_REPOSITORY_SURFACE: RepositorySurface = 'graph'
export const REPOSITORY_SURFACE_COPY = {
  navigation: 'Repository tools',
  manageWorktrees: 'Manage worktrees',
  hideWorktrees: 'Back to worktree list',
  preview: 'Result preview',
  noPreview: 'Prepare a rebase plan to preview the resulting commits.',
} as const
