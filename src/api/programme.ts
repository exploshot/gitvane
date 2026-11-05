import { commands } from '@/api/ipcCommands'
import { IpcApiError } from '@/api/ipcResult'
import type { IpcError, ProgrammeAnswerRequest, ProgrammeBuildWindow, ProviderPrIdentity, Result } from '@/types/generated/bindings'

async function result<T>(request: Promise<Result<T, IpcError>>): Promise<T> {
  const response = await request
  if (response.status === 'error') throw new IpcApiError(response.error)
  return response.data
}

export const programmeApi = {
  list: () => result(commands.programmeList(null)),
  show: (id: string) => result(commands.programmeShow(id, null)),
  answer: (request: ProgrammeAnswerRequest) => result(commands.programmeAnswer(request)),
  approve: (id: string, prId: string, revision: number, hash: string) =>
    result(commands.programmeApprove(id, prId, revision, hash)),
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
