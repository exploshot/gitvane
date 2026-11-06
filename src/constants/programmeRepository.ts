import type { ProgrammePr, ProgrammeRepositoryState } from '@/types/generated/bindings'

const PROVIDER_KEY_NUMBER_SEPARATOR = '#'

export const PROGRAMME_UNAVAILABLE_KINDS = ['notOpenedLocally', 'missing', 'invalidRepository', 'permissionDenied'] as const
export type ProgrammeUnavailableKind = typeof PROGRAMME_UNAVAILABLE_KINDS[number]
export type ProgrammeRepositoryAction = 'open' | 'clone'

export const PROGRAMME_REPOSITORY_COPY = {
  notOpenedLocally: 'Not open locally',
  missing: 'Path missing',
  invalidRepository: 'Not a repository',
  permissionDenied: 'Path not readable',
  open: 'Open repository',
  clone: 'Clone repository',
  unavailableFor: (repository: string, reason: string) => `${repository}: ${reason}`,
} as const

export const PROGRAMME_UNAVAILABLE_PRESENTATION = {
  notOpenedLocally: { label: PROGRAMME_REPOSITORY_COPY.notOpenedLocally, action: 'clone' },
  missing: { label: PROGRAMME_REPOSITORY_COPY.missing, action: 'open' },
  invalidRepository: { label: PROGRAMME_REPOSITORY_COPY.invalidRepository, action: 'open' },
  permissionDenied: { label: PROGRAMME_REPOSITORY_COPY.permissionDenied, action: 'open' },
} as const satisfies Record<ProgrammeUnavailableKind, { label: string; action: ProgrammeRepositoryAction }>

export const PROGRAMME_REPOSITORY_ACTION_LABEL = {
  open: PROGRAMME_REPOSITORY_COPY.open,
  clone: PROGRAMME_REPOSITORY_COPY.clone,
} as const satisfies Record<ProgrammeRepositoryAction, string>

export function programmeUnavailableKind(state: ProgrammeRepositoryState): ProgrammeUnavailableKind | null {
  switch (state.kind) {
    case 'available': return null
    case 'notOpenedLocally': return 'notOpenedLocally'
    case 'unavailable': return state.reason
  }
}

export function programmeRepositoryLabel(pr: ProgrammePr): string | null {
  if (pr.source.kind !== 'provider') return null
  const separator = pr.key.lastIndexOf(PROVIDER_KEY_NUMBER_SEPARATOR)
  return separator > 0 ? pr.key.slice(0, separator) : null
}
