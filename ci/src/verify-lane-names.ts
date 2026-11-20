export const VERIFY_LANE_NAMES = [
  'rust',
  'muslClippy',
  'muslDaemonTests',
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
  'ipcBindings',
] as const

export const PRODUCTION_CHECK_LANE = 'productionCheck'

export const FAST_VERIFY_LANE_NAMES = [VERIFY_LANE_NAMES[0], 'ipcBindings', PRODUCTION_CHECK_LANE] as const

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | typeof PRODUCTION_CHECK_LANE | 'macosClippy'>([
  'rust',
  'muslClippy',
  'muslDaemonTests',
  'macosClippy',
  'repositoryLeaseTests',
  'gitCredentialAttributes',
  'typecheck',
  'tauriWdio',
  'licenseAudit',
  'ipcBindings',
  PRODUCTION_CHECK_LANE,
])
