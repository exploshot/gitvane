export const WORKSPACE_TAB_ID_PREFIX = 'tab-'
export const REPOSITORY_TAB_KIND = 'repository'
export const FIRST_TAB_SEQUENCE = 1
export const TAB_SEQUENCE_STEP = 1
export const NO_TAB_INDEX = -1
export const LAST_PATH_SEGMENT_INDEX = -1
export const PREVIOUS_TAB_OFFSET = 1
export const NEXT_TAB_OFFSET = 1
export const SINGLE_TAB_REMOVAL = 1
export const CLOSED_TAB_COUNT_DELTA = 1
export const UNATTACHED_TAB_KEY = 'unattached'

export const UNC_PATH_PREFIX = '\\\\'
export const REDUNDANT_SEPARATOR_PATTERN = /([\\/])[\\/]+/g
export const REDUNDANT_SEPARATOR_REPLACEMENT = '$1'
export const TRAILING_SEPARATOR_PATTERN = /[\\/]+$/

export const WORKSPACE_TAB_COPY = {
  unnamedRepository: 'Repository',
  openWorkspacesLabel: 'Open workspaces',
  dashboardLabel: 'Dashboard',
  closeTabLabel: (label: string) => `Close ${label}`,
} as const
