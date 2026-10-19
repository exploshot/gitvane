import { UI_LOCALE } from '@/constants/locale'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { pluralize } from '@/utils/pluralize'

export const GRANT_DATE_FORMAT = { day: 'numeric', month: 'short', year: 'numeric', hour: 'numeric', minute: '2-digit' } as const

const REPOSITORY_GRANTS_UNREADABLE_PREFIX = 'repository-grants:unreadable:'
export const REPOSITORY_GRANTS_MESSAGE_IDENTITY = {
  unreadablePrefix: REPOSITORY_GRANTS_UNREADABLE_PREFIX,
  unreadable: (count: number) => `${REPOSITORY_GRANTS_UNREADABLE_PREFIX}${count}`,
  revoke: (identity: string) => `repository-grants:revoke:${identity}`,
  read: 'repository-grants:read',
  authorize: 'repository-grants:authorize',
  stale: (identity: string) => `repository-grants:stale:${identity}`,
} as const

export function formatGrantedAt(unixSeconds: number): string {
  return new Intl.DateTimeFormat(UI_LOCALE, GRANT_DATE_FORMAT).format(new Date(unixSeconds * MILLISECONDS_PER_SECOND))
}

export const REPOSITORY_GRANTS_COPY = {
  description: 'Every repository this application has been granted access to, on disk. Nothing here expires automatically — revoke a repository explicitly to take access back.',
  granted: 'Granted',
  activeStatus: 'Active in this session', restoredStatus: 'Needs authorization',
  loading: 'Loading authorised repositories…',
  empty: 'No repositories are currently authorised. Open one from the folder picker to grant it access.',
  revoke: 'Revoke', revoking: 'Revoking…',
  confirmTitle: (path: string) => `Revoke access to ${path}?`,
  confirmBody: 'GitVane will stop accessing this repository until you choose its folder again to authorize access.',
  confirmCancel: 'Cancel', confirmConfirm: 'Revoke access',
  staleNotice: 'That grant was already gone. The list below is now current.',
  retry: 'Retry',
  authorize: 'Choose folder to authorize', authorizing: 'Choosing folder…',
  unreadable: (count: number) => `${pluralize(count, 'saved repository access record')} could not be read. Access was not restored from these records. They are preserved for recovery.`,
  authorizationHelp: 'Choose the repository again in the system folder picker to grant access, then return to its saved tab and retry loading it.',
} as const
