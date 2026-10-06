export function repositoryBranchLabel(
  unavailable: boolean,
  loaded: boolean,
  name: string | null,
  copy: { unavailable: string; loading: string; detached: string },
): string {
  if (unavailable) return copy.unavailable
  if (!loaded) return copy.loading
  return name ?? copy.detached
}
