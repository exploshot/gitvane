export const VERIFY_LANE_NAMES = [
  'rust',
  'muslDaemonTests',
  'muslClippy',
  'gitCredentialAttributes',
  'ciTests',
  'licenseAudit',
] as const

export const [RUST_LANE, MUSL_DAEMON_TESTS_LANE, MUSL_CLIPPY_LANE, GIT_CREDENTIAL_ATTRIBUTES_LANE, CI_TESTS_LANE, LICENSE_AUDIT_LANE] = VERIFY_LANE_NAMES
export const MACOS_CLIPPY_LANE = 'macosClippy'

export const ADMISSION_LANE_NAMES: ReadonlySet<string> = new Set<(typeof VERIFY_LANE_NAMES)[number]>([
  LICENSE_AUDIT_LANE,
])

export const LIGHT_LANE_NAMES: ReadonlySet<string> = new Set<string>([
  CI_TESTS_LANE,
  ...ADMISSION_LANE_NAMES,
])

export const FAST_VERIFY_LANE_NAMES = [RUST_LANE, CI_TESTS_LANE, LICENSE_AUDIT_LANE] as const

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | typeof MACOS_CLIPPY_LANE>([
  RUST_LANE,
  MUSL_CLIPPY_LANE,
  MUSL_DAEMON_TESTS_LANE,
  MACOS_CLIPPY_LANE,
  GIT_CREDENTIAL_ATTRIBUTES_LANE,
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
