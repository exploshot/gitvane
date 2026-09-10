import type { IconName } from '@/constants/shell'

export const WORKSPACE_TAB_ID_PREFIX = 'tab-'
export const REPOSITORY_TAB_KIND = 'repository'
export const REVIEW_TAB_KIND = 'review'
export const FIRST_TAB_SEQUENCE = 1
export const TAB_SEQUENCE_STEP = 1
export const NO_TAB_INDEX = -1
export const LAST_PATH_SEGMENT_INDEX = -1
export const PREVIOUS_TAB_OFFSET = 1
export const NEXT_TAB_OFFSET = 1
export const SINGLE_TAB_REMOVAL = 1
export const CLOSED_TAB_COUNT_DELTA = 1
export const UNATTACHED_TAB_KEY = 'unattached'
export const COMMIT_DRAFT_INITIAL_SEQUENCE = 0
export const COMMIT_DRAFT_REVISION_STEP = 1
export const COMMIT_DRAFT_SUSPENSION_NONE = 0
export const COMMIT_DRAFT_SUSPENSION_STEP = 1

export const UNC_PATH_PREFIX = '\\\\'
export const REDUNDANT_SEPARATOR_PATTERN = /([\\/])[\\/]+/g
export const REDUNDANT_SEPARATOR_REPLACEMENT = '$1'
export const TRAILING_SEPARATOR_PATTERN = /[\\/]+$/

export const WORKSPACE_TAB_ICONS: Record<typeof REPOSITORY_TAB_KIND | typeof REVIEW_TAB_KIND, IconName> = {
  [REPOSITORY_TAB_KIND]: 'repository',
  [REVIEW_TAB_KIND]: 'pullRequests',
}

export const DASHBOARD_TAB_ICON: IconName = 'home'
export const NEW_TAB_ICON: IconName = 'plus'

export const CLASS_SEPARATOR = ' '
export const UNAVAILABLE_TAB_DIM_CLASS = 'opacity-dimmed'
export const WORKSPACE_TABS_LAYOUT_CLASSES = 'flex h-full min-w-0 shrink items-stretch'
export const WORKSPACE_TAB_SURFACE_CLASSES = {
  current: 'border-ac bg-elev text-tx',
  inactive: 'border-transparent text-tx3',
} as const
export const WORKSPACE_TAB_ERROR_CLASSES = 'min-w-0 max-w-xs shrink self-center truncate px-[var(--gc-shell-tab-padding-x)] text-gc-11 text-red'

export const WORKSPACE_TAB_COPY = {
  unnamedRepository: 'Repository',
  openWorkspacesLabel: 'Open workspaces',
  dashboardLabel: 'Dashboard',
  newTabLabel: 'Open a repository in a new tab',
  closeTabLabel: (label: string) => `Close ${label}`,
} as const

export const WORKSPACE_TAB_AGENT_BADGE_COPY = {
  label: (count: number) => `${count} active agent${count === 1 ? '' : 's'}`,
} as const

export const WORKSPACE_TAB_STATUS_LAYOUT_CLASSES = 'flex shrink-0 items-center gap-gc-6 pl-gc-6'
