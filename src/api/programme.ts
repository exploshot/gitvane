import { commands } from '@/api/ipcCommands'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import type { FlowExecution, Programme, ProgrammeApprovalReceipt, ProgrammePrApprovalState, ProgrammeQueuedBuild, ProgrammeSnapshot } from '@/types/generated/bindings'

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
