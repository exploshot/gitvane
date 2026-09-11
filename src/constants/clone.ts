export type CloneTab = 'local' | 'remote'

export const CLONE_TABS: readonly CloneTab[] = ['local', 'remote']

// see NGG-285: copy for GcCloneModal - the easy clone wizard's Local/Remote
// tabs. Remote clone form copy stays in constants/remoteClone.ts.
export const CLONE_MODAL_COPY = {
  title: 'Clone a repository',
  tabLocal: 'Local',
  tabRemote: 'Remote',
  sourceUrlLabel: 'Repository URL',
  destinationLabel: 'Destination path',
  localUnavailable: 'Cloning to a local destination is not wired up yet.',
  remoteNoSession: 'Connect to a remote host before cloning to it.',
  remoteConnectAction: 'Connect a remote host',
} as const

export const CLONE_TAB_LABELS: Record<CloneTab, string> = {
  local: CLONE_MODAL_COPY.tabLocal,
  remote: CLONE_MODAL_COPY.tabRemote,
}
