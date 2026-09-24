import { commands } from '@/types/generated/bindings'
import type {
  IpcError,
  RemoteBranchReviewUnavailableReason,
  ResolveRemoteBranchReviewRequest,
  ResolveRemoteBranchReviewResolution,
  Result,
} from '@/types/generated/bindings'

export class RemoteBranchReviewApiError extends Error {
  readonly ipcError: IpcError

  constructor(ipcError: IpcError) {
    super(ipcError.message)
    this.ipcError = ipcError
  }
}

function unwrap<T>(result: Result<T, IpcError>): T {
  if (result.status === 'error') throw new RemoteBranchReviewApiError(result.error)
  return result.data
}

export async function resolveRemoteBranchReview(
  request: ResolveRemoteBranchReviewRequest,
): Promise<ResolveRemoteBranchReviewResolution> {
  return unwrap(await commands.resolveRemoteBranchReview(request))
}

export function remoteBranchReviewUnavailableCopy(reason: RemoteBranchReviewUnavailableReason): string {
  switch (reason) {
    case 'invalidRemoteReference': return 'The selected reference is not a remote branch.'
    case 'missingSelectedRemote': return 'The selected remote is no longer configured.'
    case 'staleExpectedOid': return 'The selected remote branch changed. Open the menu again.'
    case 'unrecognizedSelectedRemote': return 'The selected remote is not connected to a provider.'
    case 'disconnectedAccount': return 'The provider account is disconnected.'
    case 'providerRepositoryNotCached': return 'The provider repository is not available.'
    case 'repositoryNotLinked': return 'This repository is not linked to the selected provider remote.'
    case 'ambiguousProviderRepository': return 'The selected provider repository is ambiguous.'
    case 'noMatchingOpenPullRequest': return 'No open pull request matches this remote branch.'
    case 'ambiguousMatchingPullRequests': return 'More than one pull request matches this remote branch.'
    case 'forkPullRequest': return 'Fork pull requests are not available from this menu.'
    case 'invalidInventoryCursor': return 'The provider returned an invalid pull request inventory.'
    case 'repeatedInventoryCursor': return 'The provider returned a repeated pull request inventory page.'
    case 'inventoryTruncated': return 'The provider pull request inventory is incomplete.'
  }
}

export async function openChangeRequestInBrowser(connectionId: string, remoteId: string, number: number): Promise<void> {
  const result = await commands.openChangeRequestInBrowser(connectionId, remoteId, number)
  if (result.status === 'error') throw new RemoteBranchReviewApiError(result.error)
}
