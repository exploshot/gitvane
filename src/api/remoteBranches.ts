import { commands } from '@/api/ipcCommands'
import type { DeleteRemoteBranchRequest, DeleteRemoteBranchOutcome, IpcError, Result } from '@/types/generated/bindings'

export function deleteRemoteBranch(repoPath: string, request: DeleteRemoteBranchRequest): Promise<Result<DeleteRemoteBranchOutcome, IpcError>> {
  return commands.deleteRemoteBranch(repoPath, request)
}
