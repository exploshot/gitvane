export const VERIFY_LANE_NAMES = [
  'rust',
  'muslClippy',
  'repositoryLeaseTests',
  'typecheck',
  'eslint',
  'vitest',
  'agentqTests',
  'youtrackTests',
  'hookTests',
  'agentqWeb',
  'tauriMcp',
  'ciTests',
] as const

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number]>([
  'rust',
  'muslClippy',
  'repositoryLeaseTests',
  'typecheck',
])
