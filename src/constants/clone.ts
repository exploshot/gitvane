export type CloneTab = 'local' | 'remote'

export const CLONE_TABS: readonly CloneTab[] = ['local', 'remote']
const CLONE_GIT_SUFFIX = '.git'
const LOCAL_PATH_SEPARATOR = '/'
const CURRENT_PATH_COMPONENT = '.'
const PARENT_PATH_COMPONENT = '..'
const NULL_CHARACTER = '\0'

export function localCloneDirectoryName(source: string): string | null {
  const url = source.trim()
  let path: string
  if (url.startsWith(LOCAL_PATH_SEPARATOR)) path = url
  else if (url.includes('://')) {
    try { path = new URL(url).pathname } catch { return null }
  } else {
    const separator = url.indexOf(':')
    if (separator <= 0) return null
    path = url.slice(separator + 1)
  }
  const components = path.split(LOCAL_PATH_SEPARATOR).filter(Boolean)
  const hasUnsafeComponent = components.some(component =>
    component === CURRENT_PATH_COMPONENT ||
    component === PARENT_PATH_COMPONENT ||
    component.includes(NULL_CHARACTER),
  )
  if (hasUnsafeComponent) return null
  const segment = components.at(-1)
  if (segment === undefined) return null
  const name = segment.endsWith(CLONE_GIT_SUFFIX) ? segment.slice(0, -CLONE_GIT_SUFFIX.length) : segment
  if (name === CURRENT_PATH_COMPONENT || name === PARENT_PATH_COMPONENT) return null
  return name.length > 0 ? name : null
}

export function localCloneDestination(parent: string, name: string): string {
  return `${parent === LOCAL_PATH_SEPARATOR ? '' : parent}${LOCAL_PATH_SEPARATOR}${name}`
}

// see NGG-285: copy for GcCloneModal - the easy clone wizard's Local/Remote
// tabs. Remote clone form copy stays in constants/remoteClone.ts.
export const CLONE_MODAL_COPY = {
  title: 'Clone a repository',
  tabLocal: 'Local',
  tabRemote: 'Remote',
  sourceUrlLabel: 'Repository URL',
  destinationLabel: 'Destination path',
  browse: 'Browse…',
  browseFailed: 'Could not choose a clone destination folder.',
  remoteNoSession: 'Connect to a remote host before cloning to it.',
  remoteConnectAction: 'Connect a remote host',
} as const

export const CLONE_TAB_LABELS: Record<CloneTab, string> = {
  local: CLONE_MODAL_COPY.tabLocal,
  remote: CLONE_MODAL_COPY.tabRemote,
}

// see NGG-297: names the pending-return intent stored on useRemoteCloneStore
// while the connect dialog takes over the clone modal's screen space.
export const CLONE_REMOTE_CONNECT_RETURN_INTENT = 'clone-modal.remote-connect-return'
