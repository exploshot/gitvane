import { commands } from '@/api/ipcCommands'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import type { FlowExecution, ProgrammeApprovalReceipt, ProgrammeQueuedBuild } from '@/types/generated/bindings'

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
