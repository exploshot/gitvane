import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type {
  PrPageResponse,
  PrQueryState,
  PrSyncSummary,
  ProviderRepository,
} from '@/types/generated/bindings'

// see NGG-228: single seam for PR dashboard IPC so vitest mocks this
// module instead of the generated bindings.
export class PullRequestApiError extends IpcApiError {}

export async function syncPullRequests(repository: ProviderRepository): Promise<PrSyncSummary> {
  return unwrapIpc(await commands.syncPullRequests(repository), PullRequestApiError)
}

export async function listCachedPullRequests(
  repository: ProviderRepository,
  stateFilter: PrQueryState | null,
  page: number,
  limit: number,
): Promise<PrPageResponse> {
  return unwrapIpc(await commands.listCachedPullRequests(repository, stateFilter, page, limit), PullRequestApiError)
}
