export const PRIVATE_TOOLING = ['.claude/hooks/git/pre-push', 'tools/youtrack/yt', 'CLAUDE.md'] as const
export const PRIVATE_TOOLING_ABSENT = 'SKIPPED: this tree holds no private development tooling'

export function privateToolingPresent(found: ReadonlyArray<string>): boolean {
  const missing = PRIVATE_TOOLING.filter(path => !found.includes(path))
  if (missing.length > 0 && missing.length < PRIVATE_TOOLING.length) {
    throw new Error(`Private development tooling is incomplete, missing: ${missing.join(', ')}`)
  }
  return missing.length === 0
}
