import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'

export const WORKING_TREE_SELECT_COLUMN_IDS = ['group', 'status', 'path'] as const
export const WORKING_TREE_COLUMN_IDS = [...WORKING_TREE_SELECT_COLUMN_IDS, 'action'] as const
export type WorkingTreeColumnId = typeof WORKING_TREE_COLUMN_IDS[number]

export const WORKING_TREE_COLUMN_TRACKS = {
  group: '96px', status: '52px', path: 'minmax(0, 1fr)', action: '84px',
} as const satisfies Record<WorkingTreeColumnId, string>

function trackList(columns: readonly WorkingTreeColumnId[]): string {
  return columns.map((column) => WORKING_TREE_COLUMN_TRACKS[column]).join(' ')
}

export const WORKING_TREE_GRID_TEMPLATE = trackList(WORKING_TREE_COLUMN_IDS)
export const WORKING_TREE_SELECT_TEMPLATE = trackList(WORKING_TREE_SELECT_COLUMN_IDS)
export const WORKING_TREE_ROW_TEMPLATE = trackList(['path', 'action'])

export const WORKING_TREE_GROUP_TONES = {
  staged: 'text-green', unstaged: 'text-amber', untracked: 'text-blue',
} as const satisfies Record<RepositoryStatusGroup, string>

export const WORKING_TREE_GROUP_LANES = {
  staged: 'bg-green', unstaged: 'bg-amber', untracked: 'bg-blue',
} as const satisfies Record<RepositoryStatusGroup, string>

export const WORKING_TREE_COPY = {
  columns: {
    group: 'State', status: 'Status', path: 'Path', action: 'Action',
  } satisfies Record<WorkingTreeColumnId, string>,
  inspect: (path: string) => `Show working changes in ${path}`,
} as const
