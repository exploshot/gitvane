import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type {
  PreviewIdentity, PreviewLocalAuthorization, PreviewProposalLayer, PreviewSession,
  PreviewIdentityOutcome, PreviewSessionOutcome,
  PreviewSettingsOutcome, PreviewStartOutcome, ResolutionContext, StartPreviewRequest,
  PreviewBounds, PreviewNavigation,
  PreviewAdapterSnapshot,
} from '@/types/generated/bindings'

export class PreviewApiError extends IpcApiError {}

let lastWebviewOwner = 0

export function nextPreviewWebviewOwner(): number {
  lastWebviewOwner = Math.max(Date.now(), lastWebviewOwner + 1)
  return lastWebviewOwner
}

export async function resolvePreviewIdentity(
  repositoryPath: string, pullRequestId: string, revision: string,
): Promise<PreviewIdentityOutcome> {
  return unwrapIpc(await commands.resolvePreviewIdentity(repositoryPath, pullRequestId, revision), PreviewApiError)
}

export type PreviewSessionTelemetry = Pick<
  PreviewSession,
  'endpoint' | 'logs' | 'droppedLogBytes' | 'guestRunning' | 'snapshotResidue'
>

export async function savePreviewProposal(
  identity: PreviewIdentity, layers: PreviewProposalLayer[], context: ResolutionContext,
): Promise<void> {
  await unwrapIpc(await commands.savePreviewProposal(identity, layers, context), PreviewApiError)
}

export async function authorizePreviewConfiguration(
  identity: PreviewIdentity, authorization: PreviewLocalAuthorization,
): Promise<void> {
  await unwrapIpc(await commands.authorizePreviewConfiguration(identity, authorization), PreviewApiError)
}

export async function getPreviewConfiguration(identity: PreviewIdentity): Promise<PreviewSettingsOutcome> {
  return unwrapIpc(await commands.getPreviewConfiguration(identity), PreviewApiError)
}

export async function startPreview(request: StartPreviewRequest): Promise<PreviewStartOutcome> {
  return unwrapIpc(await commands.startPreview(request), PreviewApiError)
}

export async function getPreviewSession(identity: PreviewIdentity): Promise<PreviewSessionOutcome> {
  return unwrapIpc(await commands.getPreviewSession(identity), PreviewApiError)
}

export async function stopPreview(identity: PreviewIdentity, generation: number): Promise<PreviewSessionOutcome> {
  return unwrapIpc(await commands.stopPreview(identity, generation), PreviewApiError)
}

export async function setPreviewViewport(sessionId: string, bounds: PreviewBounds, owner: number): Promise<void> {
  await unwrapIpc(await commands.setPreviewViewport(sessionId, bounds, owner), PreviewApiError)
}

export async function openPreviewWebview(sessionId: string, owner: number): Promise<void> {
  await unwrapIpc(await commands.openPreviewWebview(sessionId, owner), PreviewApiError)
}

export async function navigatePreview(sessionId: string, direction: PreviewNavigation): Promise<void> {
  await unwrapIpc(await commands.navigatePreview(sessionId, direction), PreviewApiError)
}

export async function closePreviewWebview(sessionId: string, owner: number): Promise<void> {
  await unwrapIpc(await commands.closePreviewWebview(sessionId, owner), PreviewApiError)
}

export async function getPreviewAdapter(sessionId: string, changedPaths: string[] | null): Promise<PreviewAdapterSnapshot> {
  return unwrapIpc(await commands.getPreviewAdapter(sessionId, changedPaths), PreviewApiError)
}

export async function focusPreviewInstance(sessionId: string, instanceId: string): Promise<void> {
  await unwrapIpc(await commands.focusPreviewInstance(sessionId, instanceId), PreviewApiError)
}
