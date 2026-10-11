import { commands, commandsForOwner } from '@/api/ipcCommands'
import type { Superseded } from '@/utils/superseded'
import type { HistorySearchOutcome, HistorySearchRequest, IpcError, JobId, Result } from '@/types/generated/bindings'

export function searchHistory(repoPath: string, request: HistorySearchRequest, job: JobId, owner?: object): Promise<Result<HistorySearchOutcome, IpcError> | Superseded> {
  return (owner === undefined ? commands : commandsForOwner(owner)).searchHistory(repoPath, request, job)
}
