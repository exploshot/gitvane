export type RemoteProviderKind = 'github' | 'gitlab' | 'unknown'

export interface RemoteProviderClassification {
  kind: RemoteProviderKind
  host: string | null
}

const SCP_LIKE_REMOTE_URL_HOST_PATTERN = /^(?:[^@/]+@)?([^:/]+):(?!\/\/)(.+)$/
const NETWORK_REMOTE_URL_PROTOCOLS = new Set(['ssh:', 'https:', 'http:', 'git:'])
const KNOWN_REMOTE_URL_PROTOCOLS = new Set([...NETWORK_REMOTE_URL_PROTOCOLS, 'file:'])
const GITHUB_HOST = 'github.com'
const GITLAB_HOST = 'gitlab.com'
const REMOTE_PATH_EDGE_SLASHES = /^\/+|\/+$/g
const REMOTE_PATH_GIT_SUFFIX = /\.git$/

export function hostFromSanitizedRemoteUrl(sanitizedUrl: string): string | null {
  const scpMatch = SCP_LIKE_REMOTE_URL_HOST_PATTERN.exec(sanitizedUrl)
  if (scpMatch !== null) {
    const host = scpMatch[1]?.toLocaleLowerCase() ?? null
    return host === null || host.length === 0 ? null : host
  }
  try {
    const url = new URL(sanitizedUrl)
    if (!NETWORK_REMOTE_URL_PROTOCOLS.has(url.protocol)) return null
    const host = url.hostname.toLocaleLowerCase()
    return host.length === 0 ? null : host
  } catch {
    return null
  }
}

export function remoteMatchesWebOrigin(sanitizedUrl: string | null, webOrigin: string): boolean {
  if (sanitizedUrl === null) return false
  const scpMatch = SCP_LIKE_REMOTE_URL_HOST_PATTERN.exec(sanitizedUrl)
  try {
    const remote = scpMatch === null ? new URL(sanitizedUrl) : null
    const origin = new URL(webOrigin)
    const remoteHost = scpMatch === null ? remote?.hostname : scpMatch[1]
    if (
      remoteHost === undefined
      || remoteHost === null
      || remoteHost.toLocaleLowerCase() !== origin.hostname.toLocaleLowerCase()
    ) return false
    if (origin.protocol !== 'https:' && origin.protocol !== 'http:') return false
    if (scpMatch !== null || remote?.protocol === 'ssh:') return true
    if (remote === null || !NETWORK_REMOTE_URL_PROTOCOLS.has(remote.protocol)) return false
    return remote.port === origin.port
  } catch {
    return false
  }
}

function normalizedRemotePath(path: string): string | null {
  const trimmed = path.replace(REMOTE_PATH_EDGE_SLASHES, '').replace(REMOTE_PATH_GIT_SUFFIX, '')
  return trimmed.length === 0 ? null : trimmed
}

export function repositoryPathFromSanitizedRemoteUrl(sanitizedUrl: string): string | null {
  const scpMatch = SCP_LIKE_REMOTE_URL_HOST_PATTERN.exec(sanitizedUrl)
  if (scpMatch !== null) return normalizedRemotePath(scpMatch[2] ?? '')
  try {
    const url = new URL(sanitizedUrl)
    if (!KNOWN_REMOTE_URL_PROTOCOLS.has(url.protocol)) return null
    return normalizedRemotePath(decodeURIComponent(url.pathname))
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
  if (isGitHubHost(host)) return { kind: 'github', host }
  if (host === GITLAB_HOST) return { kind: 'gitlab', host }
  return { kind: 'unknown', host }
}
