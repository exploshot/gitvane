import { commands } from '@/api/ipcCommands'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import type { FlowExecution, IpcError, Programme, ProgrammeAnswerRequest, ProgrammeApprovalReceipt, ProgrammeAskRequest, ProgrammeBuildWindow, ProgrammePrApprovalState, ProgrammeQueuedBuild, ProgrammeSnapshot, ProgrammeSuggestionResolutionRequest, ProviderPrIdentity, Result } from '@/types/generated/bindings'

export class ProgrammeApiError extends IpcApiError {}

export async function approveProgrammePr(programmeId: string, prKey: string, revision: number,
  contentHash: string): Promise<ProgrammeApprovalReceipt> {
  return unwrapIpc(await commands.programmeApprove(programmeId, prKey, revision, contentHash), ProgrammeApiError)
}

export async function queuedProgrammeBuilds(programmeId: string): Promise<ProgrammeQueuedBuild[]> {
  return unwrapIpc(await commands.programmeQueuedBuilds(programmeId), ProgrammeApiError)
}

export async function startProgrammeBuild(programmeId: string, prKey: string, repositoryPath: string,
  targetBranch: string, flowId: string | null): Promise<FlowExecution> {
  return unwrapIpc(await commands.programmeStartReadyBuild(programmeId, prKey, repositoryPath,
    targetBranch, flowId), ProgrammeApiError)
}

export async function listProgrammes(): Promise<Programme[]> {
  return unwrapIpc(await commands.programmeList(), ProgrammeApiError)
}

export async function showProgramme(programmeId: string): Promise<ProgrammeSnapshot> {
  return unwrapIpc(await commands.programmeShow(programmeId, null), ProgrammeApiError).snapshot
}

export async function programmeApprovalStates(programmeId: string): Promise<ProgrammePrApprovalState[]> {
  return unwrapIpc(await commands.programmeApprovalStates(programmeId), ProgrammeApiError)
}

export type ProgrammeQuestionDraft = Omit<ProgrammeAskRequest, 'programmeId' | 'prId' | 'expectedRevision'>

async function result<T>(request: Promise<Result<T, IpcError>>): Promise<T> {
  const response = await request
  if (response.status === 'error') throw new IpcApiError(response.error)
  return response.data
}

export const programmeApi = {
  list: () => result(commands.programmeListForRepository(null)),
  show: (id: string, currentPrId: string | null) => result(commands.programmeShow(id, currentPrId)),
  answer: (request: ProgrammeAnswerRequest) => result(commands.programmeAnswer(request)),
  ask: (request: ProgrammeAskRequest) => result(commands.programmeAsk(request)),
  resolveSuggestion: (request: ProgrammeSuggestionResolutionRequest) => result(commands.programmeResolveSuggestion(request)),
  approve: approveProgrammePr,
  markRead: (id: string, prId: string, revision: number, hash: string) =>
    result(commands.programmeMarkRead(id, prId, revision, hash)),
  window: (id: string, window: ProgrammeBuildWindow, revision: number) =>
    result(commands.programmeWindowSet(id, window, revision)),
  create: (title: string) => result(commands.programmeCreate(title)),
  createFromStack: (title: string, repositoryPath: string, stackId: string) =>
    result(commands.programmeCreateFromStack(title, repositoryPath, stackId)),
  nearby: (id: string) => result(commands.programmeNearby(id)),
  addProvider: (id: string, identity: ProviderPrIdentity, revision: number) =>
    result(commands.programmeAddProvider(id, identity, revision)),
}
