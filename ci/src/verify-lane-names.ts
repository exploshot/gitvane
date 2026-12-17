export const VERIFY_LANE_NAMES = [
  'rust',
  'muslDaemonTests',
  'muslClippy',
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

export const LANE_ONLY_LANE_NAMES = [VERIFY_LANE_NAMES[0]] as const

export const PRODUCTION_CHECK_LANE = 'productionCheck'

export const FAST_VERIFY_LANE_NAMES = [VERIFY_LANE_NAMES[0], PRODUCTION_CHECK_LANE, 'ciTests'] as const

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | typeof PRODUCTION_CHECK_LANE | 'macosClippy'>([
  'rust',
  'muslClippy',
  'muslDaemonTests',
  'macosClippy',
  'gitCredentialAttributes',
  'licenseAudit',
  PRODUCTION_CHECK_LANE,
])
