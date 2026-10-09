import type { IconName } from '@/constants/shell'
import { pluralNoun } from '@/utils/pluralize'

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

// see NGG-136: shared clamp math between moveTab and the drag composable's
// visual reorder, so both land a moved tab on the same bounded index.
export const TAB_MOVE_MIN_INDEX = 0
export const TAB_MOVE_INDEX_OFFSET = 1
export const TAB_MOVE_INSERT_DELETE_COUNT = 0
export const TAB_MOVE_LEFT_DELTA = -1
export const TAB_MOVE_RIGHT_DELTA = 1

export const TAB_DRAG_THRESHOLD_PX = 4
export const TAB_DRAG_CENTER_DIVISOR = 2
export const TAB_DRAG_OFFSET_ORIGIN = 0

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
export const WORKSPACE_TABS_LAYOUT_CLASSES = 'flex h-gc-32 min-w-gc-300 shrink items-stretch gap-gc-8'
export const WORKSPACE_TAB_STRIP_CLASSES = 'workspace-tab-strip flex min-w-gc-96 flex-1 gap-gc-8 overflow-x-auto'
export const WORKSPACE_TAB_SURFACE_CLASSES = {
  current: 'rounded-gc-7 border-bd bg-elev2 text-tx shadow-sm',
  inactive: 'rounded-gc-7 border-transparent text-tx2 hover:bg-elev',
} as const
export const WORKSPACE_TAB_ERROR_CLASSES = 'min-w-0 max-w-xs shrink self-center truncate px-[var(--gc-shell-tab-padding-x)] text-gc-11 text-red'

export const WORKSPACE_TAB_MIN_WIDTH_CLASS = 'min-w-gc-150'
export const WORKSPACE_TAB_REMOTE_WIDTH_CLASS = 'min-w-gc-280 max-w-gc-280'
export const WORKSPACE_TAB_MAX_WIDTH_CLASS = 'max-w-gc-238'
export const WORKSPACE_TAB_DRAG_TRANSITION_CLASS = 'transition-transform duration-150 motion-reduce:transition-none'
export const WORKSPACE_TAB_DRAGGING_CLASSES = 'relative z-10 cursor-grabbing !border-bd !bg-elev2 shadow-lg'
export const WORKSPACE_TAB_CLOSE_HIDDEN_CLASS = 'opacity-0'
export const WORKSPACE_TAB_CLOSE_VISIBLE_CLASSES = 'group-hover:opacity-100 focus-visible:opacity-100'

export const WORKSPACE_TAB_COPY = {
  unnamedRepository: 'Repository',
  openWorkspacesLabel: 'Open workspaces',
  dashboardLabel: 'Dashboard',
  tabMenuLabel: 'Open workspace tabs',
  unavailableLabel: 'Unavailable',
  newTabLabel: 'Open a repository in a new tab',
  closeTabLabel: (label: string) => `Close ${label}`,
} as const

export const WORKSPACE_TAB_AGENT_BADGE_COPY = {
  label: (count: number) => `${count} active ${pluralNoun(count, 'agent')}`,
} as const

export const WORKSPACE_TAB_STATUS_LAYOUT_CLASSES = 'flex shrink-0 items-center gap-gc-6 pl-gc-6'
export const WORKSPACE_TAB_REMOTE_STATUS_LAYOUT_CLASSES = 'min-w-0 max-w-gc-96'
