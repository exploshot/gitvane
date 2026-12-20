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

export const FAST_VERIFY_LANE_NAMES = [RUST_LANE, 'ciTests'] as const

export const HOOK_SOURCE_PREFIXES = ['.claude/hooks/', 'tools/shims/'] as const

export function touchesHookSources(changedPaths: string): boolean {
  return changedPaths.split('\n').some(path => HOOK_SOURCE_PREFIXES.some(prefix => path.startsWith(prefix)))
}

export const CARGO_LANE_NAMES = new Set<(typeof VERIFY_LANE_NAMES)[number] | 'macosClippy'>([
  'rust',
  'muslClippy',
  'muslDaemonTests',
  'macosClippy',
  'gitCredentialAttributes',
  'licenseAudit',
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
