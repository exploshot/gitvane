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

export const RUST_LANE = 'rust' satisfies (typeof VERIFY_LANE_NAMES)[number]

export const LANE_ONLY_LANE_NAMES = [RUST_LANE] as const

export const PRODUCTION_CHECK_LANE = 'productionCheck'

export const FAST_VERIFY_LANE_NAMES = [RUST_LANE, PRODUCTION_CHECK_LANE, 'ciTests'] as const

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | typeof PRODUCTION_CHECK_LANE | 'macosClippy'>([
  'rust',
  'muslClippy',
  'muslDaemonTests',
  'macosClippy',
  'gitCredentialAttributes',
  'licenseAudit',
  PRODUCTION_CHECK_LANE,
])

export function selectLanes<T extends string>(available: ReadonlyArray<T>, spec: string): ReadonlyArray<T> {
  const requested = spec.split(',').map(name => name.trim()).filter(name => name.length > 0)
  if (requested.length === 0) return available
  const unknown = requested.filter(name => !available.includes(name as T))
  if (unknown.length > 0 || new Set(requested).size !== requested.length) {
    throw new Error(`Lane filter names unknown or repeated lanes: ${requested.join(',')}`)
  }
  return available.filter(name => requested.includes(name))
}
