import type { MultiplanPr, MultiplanRepositoryState } from '@/types/generated/bindings'

export const MULTIPLAN_UNAVAILABLE_KINDS = ['notOpenedLocally', 'missing', 'invalidRepository', 'permissionDenied', 'remoteHostUnreachable'] as const
export type MultiplanUnavailableKind = typeof MULTIPLAN_UNAVAILABLE_KINDS[number]
export type MultiplanRepositoryAction = 'open' | 'clone' | 'reconnect'

const REPOSITORY_NAME_SEPARATOR = '/'

export const MULTIPLAN_REPOSITORY_COPY = {
  notOpenedLocally: 'Not open locally',
  missing: 'Path missing',
  invalidRepository: 'Not a repository',
  permissionDenied: 'Path not readable',
  remoteHostUnreachable: 'Remote host unreachable',
  open: 'Open repository',
  clone: 'Clone repository',
  reconnect: 'Reconnect',
} as const

export const MULTIPLAN_UNAVAILABLE_PRESENTATION = {
  notOpenedLocally: { label: MULTIPLAN_REPOSITORY_COPY.notOpenedLocally, action: 'clone' },
  missing: { label: MULTIPLAN_REPOSITORY_COPY.missing, action: 'open' },
  invalidRepository: { label: MULTIPLAN_REPOSITORY_COPY.invalidRepository, action: 'open' },
  permissionDenied: { label: MULTIPLAN_REPOSITORY_COPY.permissionDenied, action: 'open' },
  remoteHostUnreachable: { label: MULTIPLAN_REPOSITORY_COPY.remoteHostUnreachable, action: 'reconnect' },
} as const satisfies Record<MultiplanUnavailableKind, { label: string; action: MultiplanRepositoryAction }>

export const MULTIPLAN_REPOSITORY_ACTION_LABEL = {
  open: MULTIPLAN_REPOSITORY_COPY.open,
  clone: MULTIPLAN_REPOSITORY_COPY.clone,
  reconnect: MULTIPLAN_REPOSITORY_COPY.reconnect,
} as const satisfies Record<MultiplanRepositoryAction, string>

export function multiplanUnavailableKind(state: MultiplanRepositoryState, remoteHostUnreachable: boolean): MultiplanUnavailableKind | null {
  if (remoteHostUnreachable) return 'remoteHostUnreachable'
  switch (state.kind) {
    case 'available': return null
    case 'notOpenedLocally': return 'notOpenedLocally'
    case 'unavailable': return state.reason
  }
}

export function multiplanRepositoryLabel(pr: MultiplanPr): string {
  const { owner, name } = pr.repository
  return owner === '' ? name : `${owner}${REPOSITORY_NAME_SEPARATOR}${name}`
}

export function multiplanRepositoryPath(pr: MultiplanPr): string | null {
  return pr.repository.localPath
}
