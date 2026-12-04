export const VERIFY_LANE_NAMES = [
  'rust',
  'muslClippy',
  'muslDaemonTests',
  'repositoryLeaseTests',
  'gitCredentialAttributes',
  'agentqTests',
  'youtrackTests',
  'hookTests',
  'agentqWeb',
  'tauriMcp',
  'tauriWdio',
  'ciTests',
  'licenseAudit',
] as const

export const PRODUCTION_CHECK_LANE = 'productionCheck'

export const FAST_VERIFY_LANE_NAMES = [VERIFY_LANE_NAMES[0], PRODUCTION_CHECK_LANE] as const

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | typeof PRODUCTION_CHECK_LANE | 'macosClippy'>([
  'rust',
  'muslClippy',
  'muslDaemonTests',
  'macosClippy',
  'repositoryLeaseTests',
  'gitCredentialAttributes',
  'tauriWdio',
  'licenseAudit',
  PRODUCTION_CHECK_LANE,
])
