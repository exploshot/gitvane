export const VERIFY_LANE_NAMES = [
  'rust',
  'muslClippy',
  'muslDaemonTests',
  'repositoryLeaseTests',
  'gitCredentialAttributes',
  'youtrackTests',
  'hookTests',
  'ciTests',
  'licenseAudit',
] as const

export const LIGHT_LANE_NAMES: ReadonlySet<string> = new Set<(typeof VERIFY_LANE_NAMES)[number]>([
  'youtrackTests',
  'hookTests',
  'ciTests',
])

export const PRODUCTION_CHECK_LANE = 'productionCheck'

export const LINUX_CLIPPY_LANE = 'linuxClippy'

export const FAST_VERIFY_LANE_NAMES = [VERIFY_LANE_NAMES[0], PRODUCTION_CHECK_LANE, LINUX_CLIPPY_LANE, 'ciTests'] as const

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | typeof PRODUCTION_CHECK_LANE | typeof LINUX_CLIPPY_LANE | 'macosClippy'>([
  'rust',
  'muslClippy',
  'muslDaemonTests',
  'macosClippy',
  'repositoryLeaseTests',
  'gitCredentialAttributes',
  'licenseAudit',
  PRODUCTION_CHECK_LANE,
  LINUX_CLIPPY_LANE,
])
