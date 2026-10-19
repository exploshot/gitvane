import { commandsForOwner } from '@/api/ipcCommands'
import type { Superseded } from '@/utils/superseded'
import type { HistorySearchOutcome, HistorySearchRequest, IpcError, JobId, Result } from '@/types/generated/bindings'
import { retryTransientRead } from '@/utils/ipcError'

export function searchHistory(repoPath: string, request: HistorySearchRequest, job: JobId, owner: object): Promise<Result<HistorySearchOutcome, IpcError> | Superseded> {
  return retryTransientRead(() => commandsForOwner(owner).searchHistory(repoPath, request, job))
}
