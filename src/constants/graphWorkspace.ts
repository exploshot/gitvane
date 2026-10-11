import { COMMIT_GRAPH_RAIL_WIDTH_PX, COMMIT_GRAPH_MAX_RAIL_WIDTH_PX } from '@/constants/graph'
import { pluralize } from '@/utils/pluralize'

export const GRAPH_COLUMN_IDS = ['refs', 'graph', 'message', 'author', 'when', 'sha'] as const
export type GraphColumnId = typeof GRAPH_COLUMN_IDS[number]
export type GraphColumnWidths = Record<GraphColumnId, number>
export const GRAPH_METADATA_COLLAPSE_ORDER = ['sha', 'when', 'author'] as const satisfies readonly GraphColumnId[]
export const GRAPH_COLUMN_SHRINK_ORDER = ['sha', 'refs', 'when', 'author', 'graph', 'message'] as const satisfies readonly GraphColumnId[]
export const GRAPH_COLUMN_DEFAULTS: GraphColumnWidths = {
  refs: 180, graph: COMMIT_GRAPH_RAIL_WIDTH_PX, message: 360, author: 112, when: 64, sha: 74,
}
export const GRAPH_COLUMN_MINIMUMS: GraphColumnWidths = {
  refs: 140, graph: COMMIT_GRAPH_RAIL_WIDTH_PX, message: 180, author: 80, when: 48, sha: 56,
}
export const GRAPH_COLUMN_MAXIMUMS: GraphColumnWidths = {
  refs: 600, graph: COMMIT_GRAPH_MAX_RAIL_WIDTH_PX, message: 1600, author: 400, when: 200, sha: 400,
}
export const GRAPH_REF_PREVIEW_LIMIT = 1
export const GRAPH_REF_LABEL_MAX_LENGTH = 18
export const GRAPH_REF_LABEL_MIN_PREFIX_LENGTH = 3
export const GRAPH_REF_ELLIPSIS = '…'
export const GRAPH_WORKSPACE_COPY = {
  refs: 'Branch / tag',
  graph: 'Graph',
  message: 'Commit message',
  author: 'Author',
  when: 'When',
  sha: 'SHA',
  wip: 'WIP',
  openWorktree: 'Open Worktree',
  conflicted: (count: number) => pluralize(count, 'conflicted file'),
  modified: (count: number) => pluralize(count, 'modified file'),
  added: (count: number) => pluralize(count, 'added file'),
  deleted: (count: number) => pluralize(count, 'deleted file'),
  current: 'Current workspace',
  inspect: (path: string) => `Inspect working changes in ${path}`,
  history: 'Commit history',
  revealUnavailable: 'The selected item is not in the loaded history.',
  noMatches: 'No commits or worktrees match your search.',
  searchIncomplete: 'Search is incomplete; results include only loaded history.',
  resize: (label: string) => `Resize ${label} column`,
  additionalRefs: (count: number) => `+${count}`,
} as const

export const GRAPH_HOVER_DIM_OPACITY = 0.3
export const GRAPH_WIP_DASH = [3, 3]
export const GRAPH_HOVER_NODE_LIMIT = 5000
export const GRAPH_WIP_HOVER_TINT = 'color-mix(in srgb, var(--wip-lane-color) 14%, transparent)'

export const GRAPH_HOVER_DELAY_MS = 500

export const GRAPH_HOVER_TRANSITION_MS = 150
