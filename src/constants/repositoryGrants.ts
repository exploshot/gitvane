export const GRANT_DATE_FORMAT = { day: 'numeric', month: 'short', year: 'numeric', hour: 'numeric', minute: '2-digit' } as const

export function formatGrantedAt(unixSeconds: number): string {
  return new Intl.DateTimeFormat(undefined, GRANT_DATE_FORMAT).format(new Date(unixSeconds * 1000))
}

export const REPOSITORY_GRANTS_COPY = {
  title: 'Repository access',
  description: 'Every repository this application has been granted access to, on disk. Nothing here expires automatically — revoke a repository explicitly to take access back.',
  path: 'Path', granted: 'Granted', status: 'Status',
  activeStatus: 'Active in this session', restoredStatus: 'Restored grant, not open right now',
  loading: 'Loading authorised repositories…',
  empty: 'No repositories are currently authorised. Open one from the folder picker to grant it access.',
  revoke: 'Revoke', revoking: 'Revoking…',
  confirmTitle: (path: string) => `Revoke access to ${path}?`,
  confirmBody: 'Every IPC call for this repository will be refused, the same as a path this application has never seen, until you grant it access again through a fresh folder picker.',
  confirmCancel: 'Cancel', confirmConfirm: 'Revoke access',
  staleNotice: 'That grant was already gone. The list below is now current.',
  loadErrorPrefix: 'Could not load authorised repositories: ',
  revokeErrorPrefix: 'Could not revoke access: ',
  retry: 'Retry',
} as const
