export const STACK_GRAPH = {
  rowHeight: 40,
  richRowHeight: 148,
  expandedRowHeight: 220,
  laneWidth: 22,
  inset: 18,
  nodeRadius: 5,
  firstForkLane: 1,
  rootLevel: 1,
  overviewRowHeight: 52,
  overviewLaneWidth: 116,
  overviewWidthPadding: 10,
} as const

export const STACK_LANE_PALETTE = [
  'var(--gc-palette-teal)',
  'var(--gc-palette-blue)',
  'var(--gc-palette-rose)',
  'var(--gc-palette-amber)',
  'var(--gc-palette-violet)',
] as const

export const STACK_GRAPH_COPY = {
  label: 'Branch tree',
  step: '#',
  branch: 'Branch',
  state: 'State',
  details: 'Parent / PR base',
  graph: 'Graph',
  pullRequest: 'Pull request',
  parentBase: 'Parent / base',
  tip: 'Tip',
  aheadBehind: '↑ / ↓',
  actions: 'Branch actions',
  actionsGlyph: '⋯',
  trunk: 'Trunk',
  collapse: 'Collapse subtree',
  expand: 'Expand subtree',
  folded: 'folded',
  legend: 'Trunk at the bottom · branches grow upward · dashed cyan: secondary parent',
  missingBranch: 'Stack graph references a missing branch',
  cycle: 'Stack primary parents contain a cycle',
  multipleParents: 'Stack branch has multiple primary parents',
} as const
