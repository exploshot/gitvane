import { commands } from '@/api/ipcCommands'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import type { FlowExecution, IpcError, MultiplanAnswerRequest, MultiplanApprovalReceipt, MultiplanAskRequest, MultiplanBuildWindow, MultiplanPrApprovalState, MultiplanQueuedBuild, MultiplanSnapshot, MultiplanSuggestionResolutionRequest, ProviderPrIdentity, Result } from '@/types/generated/bindings'

export class MultiplanApiError extends IpcApiError {}

export async function approveMultiplanPr(multiplanId: string, prKey: string, revision: number,
  contentHash: string): Promise<MultiplanApprovalReceipt> {
  return unwrapIpc(await commands.multiplanApprove(multiplanId, prKey, revision, contentHash), MultiplanApiError)
}

export async function queuedMultiplanBuilds(multiplanId: string): Promise<MultiplanQueuedBuild[]> {
  return unwrapIpc(await commands.multiplanQueuedBuilds(multiplanId), MultiplanApiError)
}

export async function startMultiplanBuild(multiplanId: string, prKey: string, repositoryPath: string,
  targetBranch: string, flowId: string | null): Promise<FlowExecution> {
  return unwrapIpc(await commands.multiplanStartReadyBuild(multiplanId, prKey, repositoryPath,
    targetBranch, flowId), MultiplanApiError)
}

export async function showMultiplan(multiplanId: string): Promise<MultiplanSnapshot> {
  return unwrapIpc(await commands.multiplanShow(multiplanId, null), MultiplanApiError).snapshot
}

export async function multiplanApprovalStates(multiplanId: string): Promise<MultiplanPrApprovalState[]> {
  return unwrapIpc(await commands.multiplanApprovalStates(multiplanId), MultiplanApiError)
}

export type MultiplanQuestionDraft = Omit<MultiplanAskRequest, 'multiplanId' | 'prId' | 'expectedRevision'>

async function result<T>(request: Promise<Result<T, IpcError>>): Promise<T> {
  const response = await request
  if (response.status === 'error') throw new IpcApiError(response.error)
  return response.data
}

export const multiplanApi = {
  list: () => result(commands.multiplanListForRepository(null)),
  show: (id: string, currentPrId: string | null) => result(commands.multiplanShow(id, currentPrId)),
  answer: (request: MultiplanAnswerRequest) => result(commands.multiplanAnswer(request)),
  ask: (request: MultiplanAskRequest) => result(commands.multiplanAsk(request)),
  resolveSuggestion: (request: MultiplanSuggestionResolutionRequest) => result(commands.multiplanResolveSuggestion(request)),
  approve: approveMultiplanPr,
  markRead: (id: string, prId: string, revision: number, hash: string) =>
    result(commands.multiplanMarkRead(id, prId, revision, hash)),
  window: (id: string, window: MultiplanBuildWindow, revision: number) =>
    result(commands.multiplanWindowSet(id, window, revision)),
  create: (title: string) => result(commands.multiplanCreate(title)),
  createFromStack: (title: string, repositoryPath: string, stackId: string) =>
    result(commands.multiplanCreateFromStack(title, repositoryPath, stackId)),
  nearby: (id: string) => result(commands.multiplanNearby(id)),
  addProvider: (id: string, identity: ProviderPrIdentity, revision: number) =>
    result(commands.multiplanAddProvider(id, identity, revision)),
}
