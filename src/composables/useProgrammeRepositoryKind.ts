import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { programmeUnavailableKind } from '@/constants/programmeRepository'
import type { ProgrammeUnavailableKind } from '@/constants/programmeRepository'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { ProgrammePr } from '@/types/generated/bindings'

export function useProgrammeRepositoryKind() {
  const connections = useRemoteConnectionsStore()

  function remoteHostUnreachable(pr: ProgrammePr): boolean {
    const path = pr.repository.localPath
    return isRemoteRepository(path) && connections.recordFor(path)?.health.status === 'disconnected'
  }

  function kindFor(pr: ProgrammePr): ProgrammeUnavailableKind | null {
    return programmeUnavailableKind(pr.repositoryState, remoteHostUnreachable(pr))
  }

  return { kindFor }
}
