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

export const [RUST_LANE, MUSL_DAEMON_TESTS_LANE, MUSL_CLIPPY_LANE, GIT_CREDENTIAL_ATTRIBUTES_LANE, YOUTRACK_TESTS_LANE, HOOK_TESTS_LANE, CI_TESTS_LANE, LICENSE_AUDIT_LANE] = VERIFY_LANE_NAMES
export const MACOS_CLIPPY_LANE = 'macosClippy'

export const LIGHT_LANE_NAMES: ReadonlySet<string> = new Set<(typeof VERIFY_LANE_NAMES)[number]>([
  YOUTRACK_TESTS_LANE,
  HOOK_TESTS_LANE,
  CI_TESTS_LANE,
])

export const FAST_VERIFY_LANE_NAMES = [RUST_LANE, CI_TESTS_LANE] as const

export const HOOK_SOURCE_PREFIXES = ['.claude/hooks/', 'tools/shims/', 'tools/ci/touched_lanes.py'] as const

export function touchesHookSources(changedPaths: string): boolean {
  return changedPaths.split('\n').some(path => HOOK_SOURCE_PREFIXES.some(prefix => path.startsWith(prefix)))
}

const GUARD_LANES = new Map<string, string>([
  [YOUTRACK_TESTS_LANE, 'tools/youtrack/yt'],
  [HOOK_TESTS_LANE, '.claude/hooks/git/pre-push'],
])

export function guardLanes<T extends string>(names: ReadonlyArray<T>, guards: ReadonlyArray<string>): ReadonlyArray<T> {
  return names.filter(name => {
    const guard = GUARD_LANES.get(name)
    return guard === undefined || guards.includes(guard)
  })
}

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | typeof MACOS_CLIPPY_LANE>([
  RUST_LANE,
  MUSL_CLIPPY_LANE,
  MUSL_DAEMON_TESTS_LANE,
  MACOS_CLIPPY_LANE,
  GIT_CREDENTIAL_ATTRIBUTES_LANE,
  LICENSE_AUDIT_LANE,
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
