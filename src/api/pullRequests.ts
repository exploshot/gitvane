import { commands } from '@/types/generated/bindings'
import type {
  IpcError,
  PrPageResponse,
  PrQueryState,
  PrSyncSummary,
  ProviderRepository,
  Result,
} from '@/types/generated/bindings'

// see NGG-228: single seam for PR dashboard IPC so vitest mocks this
// module instead of the generated bindings.
export class PullRequestApiError extends Error {
  readonly ipcError: IpcError

  constructor(ipcError: IpcError) {
    super(ipcError.message)
    this.ipcError = ipcError
  }
}

function unwrap<T>(result: Result<T, IpcError>): T {
  if (result.status === 'error') throw new PullRequestApiError(result.error)
  return result.data
}

export async function syncPullRequests(repository: ProviderRepository): Promise<PrSyncSummary> {
  return unwrap(await commands.syncPullRequests(repository))
}

export async function listCachedPullRequests(
  repository: ProviderRepository,
  stateFilter: PrQueryState | null,
  page: number,
  limit: number,
): Promise<PrPageResponse> {
  return unwrap(await commands.listCachedPullRequests(repository, stateFilter, page, limit))
}
