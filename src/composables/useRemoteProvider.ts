export type RemoteProviderKind = 'github' | 'unknown'

export interface RemoteProviderClassification {
  kind: RemoteProviderKind
  host: string | null
}

const SCP_LIKE_REMOTE_URL_HOST_PATTERN = /^(?:[^@/]+@)?([^:/]+):/
const GITHUB_HOST = 'github.com'

export function hostFromSanitizedRemoteUrl(sanitizedUrl: string): string | null {
  try {
    const host = new URL(sanitizedUrl).hostname.toLocaleLowerCase()
    return host.length === 0 ? null : host
  } catch {
    const match = SCP_LIKE_REMOTE_URL_HOST_PATTERN.exec(sanitizedUrl)
    const host = match?.[1]?.toLocaleLowerCase() ?? null
    return host === null || host.length === 0 ? null : host
  }
}

function isGitHubHost(host: string): boolean {
  return host === GITHUB_HOST || host.endsWith(`.${GITHUB_HOST}`)
}

export function classifyRemoteProvider(sanitizedUrl: string | null): RemoteProviderClassification {
  if (sanitizedUrl === null) return { kind: 'unknown', host: null }
  const host = hostFromSanitizedRemoteUrl(sanitizedUrl)
  if (host === null) return { kind: 'unknown', host: null }
  return { kind: isGitHubHost(host) ? 'github' : 'unknown', host }
}
