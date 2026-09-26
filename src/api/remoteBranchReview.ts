import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type { ResolveRemoteBranchReviewRequest, ResolveRemoteBranchReviewResolution } from '@/types/generated/bindings'

export class RemoteBranchReviewApiError extends IpcApiError {}

export async function resolveRemoteBranchReview(
  request: ResolveRemoteBranchReviewRequest,
): Promise<ResolveRemoteBranchReviewResolution> {
  return unwrapIpc(await commands.resolveRemoteBranchReview(request), RemoteBranchReviewApiError)
}

export async function openChangeRequestInBrowser(connectionId: string, remoteId: string, number: number): Promise<void> {
  unwrapIpc(await commands.openChangeRequestInBrowser(connectionId, remoteId, number), RemoteBranchReviewApiError)
}
