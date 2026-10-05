export const VERIFY_LANE_NAMES = [
  'rust',
  'muslClippy',
  'repositoryLeaseTests',
  'gitCredentialAttributes',
  'typecheck',
  'eslint',
  'vitest',
  'agentqTests',
  'youtrackTests',
  'hookTests',
  'agentqWeb',
  'tauriMcp',
  'tauriWdio',
  'ciTests',
  'licenseAudit',
] as const

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | 'macosClippy'>([
  'rust',
  'muslClippy',
  'macosClippy',
  'repositoryLeaseTests',
  'gitCredentialAttributes',
  'typecheck',
  'tauriWdio',
  'licenseAudit',
])
