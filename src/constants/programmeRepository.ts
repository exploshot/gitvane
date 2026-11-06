import type { ProgrammePr, ProgrammeRepositoryState } from '@/types/generated/bindings'

export const PROGRAMME_UNAVAILABLE_KINDS = ['notOpenedLocally', 'missing', 'invalidRepository', 'permissionDenied', 'remoteHostUnreachable'] as const
export type ProgrammeUnavailableKind = typeof PROGRAMME_UNAVAILABLE_KINDS[number]
export type ProgrammeRepositoryAction = 'open' | 'clone' | 'reconnect'

const REPOSITORY_NAME_SEPARATOR = '/'

export const PROGRAMME_REPOSITORY_COPY = {
  notOpenedLocally: 'Not open locally',
  missing: 'Path missing',
  invalidRepository: 'Not a repository',
  permissionDenied: 'Path not readable',
  remoteHostUnreachable: 'Remote host unreachable',
  open: 'Open repository',
  clone: 'Clone repository',
  reconnect: 'Reconnect',
} as const

export const PROGRAMME_UNAVAILABLE_PRESENTATION = {
  notOpenedLocally: { label: PROGRAMME_REPOSITORY_COPY.notOpenedLocally, action: 'clone' },
  missing: { label: PROGRAMME_REPOSITORY_COPY.missing, action: 'open' },
  invalidRepository: { label: PROGRAMME_REPOSITORY_COPY.invalidRepository, action: 'open' },
  permissionDenied: { label: PROGRAMME_REPOSITORY_COPY.permissionDenied, action: 'open' },
  remoteHostUnreachable: { label: PROGRAMME_REPOSITORY_COPY.remoteHostUnreachable, action: 'reconnect' },
} as const satisfies Record<ProgrammeUnavailableKind, { label: string; action: ProgrammeRepositoryAction }>

export const PROGRAMME_REPOSITORY_ACTION_LABEL = {
  open: PROGRAMME_REPOSITORY_COPY.open,
  clone: PROGRAMME_REPOSITORY_COPY.clone,
  reconnect: PROGRAMME_REPOSITORY_COPY.reconnect,
} as const satisfies Record<ProgrammeRepositoryAction, string>

export function programmeUnavailableKind(state: ProgrammeRepositoryState, remoteHostUnreachable: boolean): ProgrammeUnavailableKind | null {
  if (remoteHostUnreachable) return 'remoteHostUnreachable'
  switch (state.kind) {
    case 'available': return null
    case 'notOpenedLocally': return 'notOpenedLocally'
    case 'unavailable': return state.reason
  }
}

export function programmeRepositoryLabel(pr: ProgrammePr): string {
  const { owner, name } = pr.repository
  return owner === '' ? name : `${owner}${REPOSITORY_NAME_SEPARATOR}${name}`
}

export function programmeRepositoryPath(pr: ProgrammePr): string | null {
  return pr.repository.localPath
}
