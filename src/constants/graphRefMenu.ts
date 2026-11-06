import { LAYER } from '@/constants/layers'
import type { RefKind } from '@/types/generated/bindings'
import { pluralize } from '@/utils/pluralize'

export const GRAPH_REF_MENU_ROW_HEIGHT_PX = 30
export const GRAPH_REF_MENU_OVERSCAN_ROWS = 4
export const GRAPH_REF_MENU_ATTRIBUTE = 'data-graph-ref-menu'
export const GRAPH_REF_MENU_ITEM_ATTRIBUTE = 'data-graph-ref-item'
export const GRAPH_REF_MENU_TRIGGER_ATTRIBUTE = 'data-ref-menu-trigger'
export const GRAPH_REF_MENU_ACTION_ATTRIBUTE = 'data-graph-ref-action'
export const COMMIT_ROW_SELECT_ATTRIBUTE = 'data-commit-row-select'

export const GRAPH_REF_MENU_GEOMETRY = {
  width: 360,
  layer: LAYER.menu,
  margin: 12,
  gap: 4,
  chromeHeight: 30,
  maximumHeight: 300,
  openDelayMs: 120,
  closeDelayMs: 220,
} as const

export const GRAPH_REF_MENU_KEYS = {
  open: 'ArrowDown',
  down: 'ArrowDown',
  up: 'ArrowUp',
  first: 'Home',
  last: 'End',
  dismiss: 'Escape',
  tab: 'Tab',
} as const

export const GRAPH_REF_KIND_COPY = {
  localBranch: 'Local branch',
  remoteBranch: 'Remote branch',
  tag: 'Tag',
} as const satisfies Record<RefKind, string>

export const GRAPH_REF_MENU_COPY = {
  trigger: (count: number) => `Inspect ${pluralize(count, 'ref')} on this commit`,
  heading: 'Refs on this commit',
  current: 'Current',
  worktree: (path: string) => `Checked out in ${path}`,
  switchBranch: 'Switch branch',
  openWorktree: 'Open worktree',
  readOnly: 'No checkout from here',
  empty: 'No refs point at this commit.',
  unavailable: 'The ref or repository changed. Open the ref list again.',
  worktreesLoading: 'Wait until registered worktrees have loaded.',
  failed: 'The branch action could not be completed.',
  busy: 'Wait for the current repository operation to finish.',
} as const
