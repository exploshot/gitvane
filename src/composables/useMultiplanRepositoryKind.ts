import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { multiplanUnavailableKind } from '@/constants/multiplanRepository'
import type { MultiplanUnavailableKind } from '@/constants/multiplanRepository'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { MultiplanPr } from '@/types/generated/bindings'

export function useMultiplanRepositoryKind() {
  const connections = useRemoteConnectionsStore()

  function remoteHostUnreachable(pr: MultiplanPr): boolean {
    const path = pr.repository.localPath
    return isRemoteRepository(path) && connections.recordFor(path)?.health.status === 'disconnected'
  }

  function kindFor(pr: MultiplanPr): MultiplanUnavailableKind | null {
    return multiplanUnavailableKind(pr.repositoryState, remoteHostUnreachable(pr))
  }

  return { kindFor }
}
