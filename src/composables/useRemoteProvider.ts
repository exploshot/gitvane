export type RemoteProviderKind = 'github' | 'unknown'

export interface RemoteProviderClassification {
  kind: RemoteProviderKind
  host: string | null
}

const SCP_LIKE_REMOTE_URL_HOST_PATTERN = /^(?:[^@/]+@)?([^:/]+):(?!\/\/)(.+)$/
const KNOWN_REMOTE_URL_PROTOCOLS = new Set(['ssh:', 'https:', 'http:', 'git:', 'file:'])
const GITHUB_HOST = 'github.com'

export function hostFromSanitizedRemoteUrl(sanitizedUrl: string): string | null {
  const scpMatch = SCP_LIKE_REMOTE_URL_HOST_PATTERN.exec(sanitizedUrl)
  if (scpMatch !== null) {
    const host = scpMatch[1]?.toLocaleLowerCase() ?? null
    return host === null || host.length === 0 ? null : host
  }
  try {
    const url = new URL(sanitizedUrl)
    if (!KNOWN_REMOTE_URL_PROTOCOLS.has(url.protocol)) return null
    const host = url.hostname.toLocaleLowerCase()
    return host.length === 0 ? null : host
  } catch {
    return null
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
